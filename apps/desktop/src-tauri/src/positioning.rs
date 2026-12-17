//! Pure-Rust, platform-agnostic placement and viewport layout math for UniSync Aether v5.0:
//! - 4-quadrant DPI-aware caret/cursor anchoring for the Quick Copied Stack (`332px`)
//! - Edge-pinned vertical shrink-wrap (`preserve_vertical_edge`) keeping the popup glued to the caret
//! - Dynamic `260px` Mini-Peek sidecar wing expansion (auto-flipping left near right display edges)
//! - Multi-monitor selection & disconnected-monitor recovery to primary monitor center
//! - Bottom-docked Quick Shelf geometry (`268px` / `256px`, `max 1440px`, `12px` margin)
//! - `CD-10` responsive visible device tab caps (`K = 2..6`)

#![allow(dead_code)]

use serde::{Deserialize, Serialize};

/// Default logical width of the Quick Copied Stack micro-popover (`332px`).
pub const STACK_DEFAULT_WIDTH_LOGICAL: f64 = 332.0;
/// Minimum logical height of the Quick Copied Stack micro-popover (`120px`).
pub const STACK_MIN_HEIGHT_LOGICAL: f64 = 120.0;
/// Maximum idle logical height of the Quick Copied Stack without Queue Sub-Bar (`426px`).
pub const STACK_MAX_IDLE_HEIGHT_LOGICAL: f64 = 426.0;
/// Maximum logical height of the Quick Copied Stack with Queue Sub-Bar (`454px`).
pub const STACK_MAX_HEIGHT_LOGICAL: f64 = 454.0;
/// Default logical width of the `Space` / `Cmd+Y` Mini-Peek sidecar wing (`260px`).
pub const PEEK_DEFAULT_WIDTH_LOGICAL: f64 = 260.0;
/// Logical gap between the Copied Stack body and the Mini-Peek sidecar wing (`6px`).
pub const PEEK_GAP_LOGICAL: f64 = 6.0;
/// Logical clearance between the live text caret / cursor and the Copied Stack (`8px`).
pub const STACK_CARET_GAP_LOGICAL: f64 = 8.0;
/// Logical work-area margin enforced around the Copied Stack (`10px`).
pub const STACK_EDGE_PAD_LOGICAL: f64 = 10.0;

/// Maximum logical width of the bottom-docked Quick Shelf overlay (`1440px`).
pub const SHELF_MAX_WIDTH_LOGICAL: f64 = 1440.0;
/// Logical margin separating Quick Shelf from monitor work-area bottom and side edges (`12px`).
pub const SHELF_MARGIN_LOGICAL: f64 = 12.0;
/// Logical display width threshold between standard (`268px`) and compact (`256px`) Quick Shelf.
pub const SHELF_COMPACT_BREAKPOINT_LOGICAL: f64 = 1200.0;
/// Logical height of the Quick Shelf when monitor logical width `>= 1200px` (`268px`).
pub const SHELF_HEIGHT_STANDARD_LOGICAL: f64 = 268.0;
/// Logical height of the Quick Shelf when monitor logical width `< 1200px` (`256px`).
pub const SHELF_HEIGHT_COMPACT_LOGICAL: f64 = 256.0;

/// Logical width of the right-edge non-activating Ambient HUD stack (`352px`).
pub const AMBIENT_HUD_WIDTH_LOGICAL: f64 = 352.0;
/// Minimum logical height of the Ambient HUD stack (`120px`).
pub const AMBIENT_HUD_MIN_HEIGHT_LOGICAL: f64 = 120.0;
/// Maximum logical height of the Ambient HUD stack (`560px`).
pub const AMBIENT_HUD_MAX_HEIGHT_LOGICAL: f64 = 560.0;
/// Logical margin separating Ambient HUD from monitor work-area right and bottom edges (`16px`).
pub const AMBIENT_HUD_MARGIN_LOGICAL: f64 = 16.0;

/// Default logical dimensions of the ephemeral `shelf-popover` in `+N` Devices mode (`320×400px`).
pub const SHELF_POPOVER_DEVICES_WIDTH_LOGICAL: f64 = 320.0;
pub const SHELF_POPOVER_DEVICES_HEIGHT_LOGICAL: f64 = 400.0;
/// Default logical dimensions of the ephemeral `shelf-popover` in Quick Look mode (`420×340px`, `CD-08`).
pub const SHELF_POPOVER_QUICK_LOOK_WIDTH_LOGICAL: f64 = 420.0;
pub const SHELF_POPOVER_QUICK_LOOK_HEIGHT_LOGICAL: f64 = 340.0;
/// Logical gap between `shelf-popover` and its anchor target (`10px`).
pub const SHELF_POPOVER_GAP_LOGICAL: f64 = 10.0;

/// Origin of the desktop anchor point used to position the Quick Copied Stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorSource {
    TextCaret,
    MousePointer,
    ActiveWindowCenter,
    MonitorCenter,
}

/// Coordinate space of anchor and monitor work-area geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordSpace {
    /// Physical desktop pixels (Windows Per-Monitor DPI v2, Linux X11).
    PhysicalPx,
    /// Logical top-left screen points (macOS CoreGraphics / Cocoa logical coordinates).
    LogicalPt,
}

/// Anchor rectangle in the monitor's native [`CoordSpace`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnchorRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    /// Line height of caret (~18–24px logical) or cursor clearance (~16px logical).
    pub height: i32,
    pub source: AnchorSource,
    pub space: CoordSpace,
}

/// Selected placement quadrant relative to the anchor caret/cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorQuadrant {
    /// Q1 (Default): right of caret, below active typing line.
    BottomRight,
    /// Q2: flipped left near the right monitor edge, below active typing line.
    BottomLeft,
    /// Q3: right of caret, flipped above the caret near the bottom taskbar/Dock.
    TopRight,
    /// Q4: flipped left and above near the bottom-right corner.
    TopLeft,
}

impl AnchorQuadrant {
    /// Returns `true` when the stack is anchored above the caret (`TopRight` or `TopLeft`).
    pub fn is_above(self) -> bool {
        matches!(self, Self::TopRight | Self::TopLeft)
    }

    /// Returns `true` when the stack is flipped left of the caret (`BottomLeft` or `TopLeft`).
    pub fn is_left(self) -> bool {
        matches!(self, Self::BottomLeft | Self::TopLeft)
    }
}

/// Side on which the `260px` Mini-Peek sidecar opens relative to the Copied Stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeekSide {
    Right,
    Left,
}

/// Usable monitor work area (excluding OS taskbar, Dock, menu bar, or top notch).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WorkAreaRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale_factor: f64,
    pub is_primary: bool,
}

impl WorkAreaRect {
    /// Exclusive right coordinate (`x + width`).
    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.width)
    }

    /// Exclusive bottom coordinate (`y + height`).
    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.height)
    }

    /// Returns `true` if `(px, py)` lies inside the half-open work area `[x, right) × [y, bottom)`.
    pub fn contains_point(&self, px: i32, py: i32) -> bool {
        self.width > 0
            && self.height > 0
            && px >= self.x
            && px < self.right()
            && py >= self.y
            && py < self.bottom()
    }

    /// Center coordinate of the work area in its native coordinate space.
    pub fn center(&self) -> (i32, i32) {
        (
            self.x.saturating_add(self.width / 2),
            self.y.saturating_add(self.height / 2),
        )
    }
}

/// Computed placement for the Quick Copied Stack popover in the anchor's [`CoordSpace`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StackPlacement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub quadrant: AnchorQuadrant,
    pub peek_side: PeekSide,
    /// Pinned vertical edge in native coordinates: `y` for Q1/Q2, `y + height` for Q3/Q4.
    pub anchor_edge_y: i32,
    pub scale_factor: f64,
}

/// Computed expanded window geometry when the `260px` Mini-Peek sidecar wing is toggled open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeekPlacement {
    pub expanded_x: i32,
    pub expanded_y: i32,
    pub expanded_width: i32,
    pub expanded_height: i32,
    pub peek_side: PeekSide,
    pub peek_width: i32,
    pub peek_gap: i32,
    /// Horizontal offset of the `332px` stack body inside the expanded window (`0` for `Right`,
    /// `peek_width + peek_gap` for `Left`) so the stack remains anchored in place.
    pub stack_offset_x: i32,
}

/// Computed placement for the bottom-docked Quick Shelf overlay.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShelfPlacement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub logical_width: f64,
    pub logical_height: f64,
    pub monitor_index: usize,
    pub scale_factor: f64,
    pub visible_device_cap: usize,
}

/// Computed native-space window geometry for auxiliary overlays (`ambient-hud`, `shelf-popover`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OverlayWindowRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale_factor: f64,
}

fn sanitize_scale(scale: f64) -> f64 {
    if scale.is_finite() {
        scale.max(0.5)
    } else {
        1.0
    }
}

fn unit_scale_for_space(space: CoordSpace, scale: f64) -> f64 {
    match space {
        CoordSpace::PhysicalPx => sanitize_scale(scale),
        CoordSpace::LogicalPt => 1.0,
    }
}

fn clamp_stack_logical_height(stack_h: f64) -> f64 {
    if stack_h.is_finite() {
        stack_h.clamp(STACK_MIN_HEIGHT_LOGICAL, STACK_MAX_HEIGHT_LOGICAL)
    } else {
        STACK_MAX_IDLE_HEIGHT_LOGICAL
    }
}

fn choose_peek_side(
    stack_x: i32,
    stack_w: i32,
    peek_w: i32,
    peek_gap: i32,
    pad: i32,
    work_area: WorkAreaRect,
) -> PeekSide {
    let min_x = work_area.x.saturating_add(pad);
    let max_right = work_area.right().saturating_sub(pad);
    let room_right = max_right.saturating_sub(
        stack_x
            .saturating_add(stack_w)
            .saturating_add(peek_gap),
    );
    let room_left = stack_x.saturating_sub(peek_gap).saturating_sub(min_x);
    if room_right >= peek_w || room_right >= room_left {
        PeekSide::Right
    } else {
        PeekSide::Left
    }
}

/// Computes DPI-aware, 4-quadrant clamped Quick Copied Stack placement inside `work_area`.
///
/// Respects `anchor.space`:
/// - [`CoordSpace::PhysicalPx`] scales logical dimensions by `scale.max(0.5)`.
/// - [`CoordSpace::LogicalPt`] uses `unit_scale = 1.0` so macOS Retina 2× logical coordinates
///   never double-scale while still recording the display's `scale_factor`.
pub fn compute_stack_placement(
    anchor: AnchorRect,
    work_area: WorkAreaRect,
    stack_w: f64,
    stack_h: f64,
    scale: f64,
) -> StackPlacement {
    let sanitized_scale = sanitize_scale(scale);
    let unit_scale = unit_scale_for_space(anchor.space, sanitized_scale);

    let logical_w = if stack_w.is_finite() && stack_w > 0.0 {
        stack_w
    } else {
        STACK_DEFAULT_WIDTH_LOGICAL
    };
    let logical_h = clamp_stack_logical_height(stack_h);

    let pad = (STACK_EDGE_PAD_LOGICAL * unit_scale).round() as i32;
    let gap = (STACK_CARET_GAP_LOGICAL * unit_scale).round() as i32;
    let peek_w = (PEEK_DEFAULT_WIDTH_LOGICAL * unit_scale).round() as i32;
    let peek_gap = (PEEK_GAP_LOGICAL * unit_scale).round() as i32;

    let desired_w = (logical_w * unit_scale).round().max(1.0) as i32;
    let desired_h = (logical_h * unit_scale).round().max(1.0) as i32;

    let pop_w = if work_area.width > 0 {
        desired_w.min(work_area.width.saturating_sub(2 * pad).max(1))
    } else {
        desired_w
    };
    let pop_h = if work_area.height > 0 {
        desired_h.min(work_area.height.saturating_sub(2 * pad).max(1))
    } else {
        desired_h
    };

    let min_x = work_area.x.saturating_add(pad);
    let max_x = work_area
        .right()
        .saturating_sub(pad)
        .saturating_sub(pop_w)
        .max(min_x);
    let min_y = work_area.y.saturating_add(pad);
    let max_y = work_area
        .bottom()
        .saturating_sub(pad)
        .saturating_sub(pop_h)
        .max(min_y);

    let (x, y, quadrant) = match anchor.source {
        AnchorSource::MonitorCenter => {
            let cx = work_area
                .x
                .saturating_add((work_area.width.saturating_sub(pop_w)) / 2);
            let cy = work_area
                .y
                .saturating_add((work_area.height.saturating_sub(pop_h)) / 2);
            (
                cx.clamp(min_x, max_x),
                cy.clamp(min_y, max_y),
                AnchorQuadrant::BottomRight,
            )
        }
        AnchorSource::ActiveWindowCenter => {
            let center_x = anchor.x.saturating_add(anchor.width / 2);
            let center_y = anchor.y.saturating_add(anchor.height / 2);
            let cx = center_x.saturating_sub(pop_w / 2);
            let cy = center_y.saturating_sub(pop_h / 2);
            (
                cx.clamp(min_x, max_x),
                cy.clamp(min_y, max_y),
                AnchorQuadrant::BottomRight,
            )
        }
        AnchorSource::TextCaret | AnchorSource::MousePointer => {
            // 1. Vertical preference: below caret (never obscures active line), flip above if clipped.
            let anchor_h = anchor.height.max(0);
            let below_y = anchor.y.saturating_add(anchor_h).saturating_add(gap);
            let above_y = anchor.y.saturating_sub(gap).saturating_sub(pop_h);
            let (y, is_top) = if below_y <= max_y {
                (below_y.max(min_y), false)
            } else if above_y >= min_y {
                (above_y.min(max_y), true)
            } else {
                (below_y.clamp(min_y, max_y), false)
            };

            // 2. Horizontal preference: right of caret, flip left if clipped by right work-area edge.
            let right_x = anchor.x;
            let left_x = anchor.x.saturating_sub(pop_w);
            let (x, is_left) = if right_x <= max_x {
                (right_x.max(min_x), false)
            } else if left_x >= min_x {
                (left_x.min(max_x), true)
            } else {
                (right_x.clamp(min_x, max_x), false)
            };

            let quadrant = match (is_top, is_left) {
                (false, false) => AnchorQuadrant::BottomRight,
                (false, true) => AnchorQuadrant::BottomLeft,
                (true, false) => AnchorQuadrant::TopRight,
                (true, true) => AnchorQuadrant::TopLeft,
            };

            (x, y, quadrant)
        }
    };

    let anchor_edge_y = if quadrant.is_above() {
        y.saturating_add(pop_h)
    } else {
        y
    };

    let peek_side = choose_peek_side(x, pop_w, peek_w, peek_gap, pad, work_area);

    StackPlacement {
        x,
        y,
        width: pop_w,
        height: pop_h,
        quadrant,
        peek_side,
        anchor_edge_y,
        scale_factor: sanitized_scale,
    }
}

/// Dynamically shrinks or grows an open Copied Stack while keeping its anchor edge pinned:
/// - In Q1/Q2 (`BottomRight` / `BottomLeft`): top edge stays pinned at `current.anchor_edge_y`.
/// - In Q3/Q4 (`TopRight` / `TopLeft`): bottom edge stays pinned at `current.anchor_edge_y`.
pub fn preserve_vertical_edge(
    current: &StackPlacement,
    work_area: WorkAreaRect,
    new_stack_h: f64,
    space: CoordSpace,
) -> StackPlacement {
    let unit_scale = unit_scale_for_space(space, current.scale_factor);
    let logical_h = clamp_stack_logical_height(new_stack_h);
    let pad = (STACK_EDGE_PAD_LOGICAL * unit_scale).round() as i32;
    let desired_h = (logical_h * unit_scale).round().max(1.0) as i32;

    let new_h = if work_area.height > 0 {
        desired_h.min(work_area.height.saturating_sub(2 * pad).max(1))
    } else {
        desired_h
    };

    let min_y = work_area.y.saturating_add(pad);
    let max_y = work_area
        .bottom()
        .saturating_sub(pad)
        .saturating_sub(new_h)
        .max(min_y);

    let desired_y = if current.quadrant.is_above() {
        current.anchor_edge_y.saturating_sub(new_h)
    } else {
        current.anchor_edge_y
    };
    let new_y = desired_y.clamp(min_y, max_y);

    StackPlacement {
        x: current.x,
        y: new_y,
        width: current.width,
        height: new_h,
        quadrant: current.quadrant,
        peek_side: current.peek_side,
        anchor_edge_y: current.anchor_edge_y,
        scale_factor: current.scale_factor,
    }
}

/// Computes the transiently expanded window geometry for the `Space` / `Cmd+Y` Mini-Peek wing.
///
/// Expands window width by `peek_width + peek_gap` (default `260 + 6` logical). When expanding
/// right would clip the work-area edge, flips to [`PeekSide::Left`] and shifts `expanded_x` left
/// with `stack_offset_x = peek_width + peek_gap` so the Copied Stack body stays anchored in place.
pub fn compute_peek_placement(
    stack: &StackPlacement,
    work_area: WorkAreaRect,
    peek_logical_w: f64,
    space: CoordSpace,
) -> PeekPlacement {
    let unit_scale = unit_scale_for_space(space, stack.scale_factor);
    let logical_peek_w = if peek_logical_w.is_finite() && peek_logical_w > 0.0 {
        peek_logical_w
    } else {
        PEEK_DEFAULT_WIDTH_LOGICAL
    };

    let peek_width = (logical_peek_w * unit_scale).round().max(1.0) as i32;
    let peek_gap = (PEEK_GAP_LOGICAL * unit_scale).round().max(0.0) as i32;
    let pad = (STACK_EDGE_PAD_LOGICAL * unit_scale).round() as i32;
    let wing_total = peek_width.saturating_add(peek_gap);
    let expanded_width = stack.width.saturating_add(wing_total);

    let peek_side = choose_peek_side(stack.x, stack.width, peek_width, peek_gap, pad, work_area);

    let min_x = work_area.x.saturating_add(pad);
    let max_x = work_area
        .right()
        .saturating_sub(pad)
        .saturating_sub(expanded_width)
        .max(min_x);

    let (raw_expanded_x, stack_offset_x) = match peek_side {
        PeekSide::Right => (stack.x, 0),
        PeekSide::Left => (stack.x.saturating_sub(wing_total), wing_total),
    };
    let expanded_x = raw_expanded_x.clamp(min_x, max_x);

    PeekPlacement {
        expanded_x,
        expanded_y: stack.y,
        expanded_width,
        expanded_height: stack.height,
        peek_side,
        peek_width,
        peek_gap,
        stack_offset_x,
    }
}

/// Returns the index of the first monitor whose work area contains `point`.
pub fn select_monitor_for_point(point: (i32, i32), monitors: &[WorkAreaRect]) -> Option<usize> {
    monitors
        .iter()
        .position(|monitor| monitor.contains_point(point.0, point.1))
}

/// Resolves the monitor containing `anchor` and places the Quick Copied Stack.
///
/// If `anchor` does not lie inside any active monitor (e.g., RDP or dock-disconnect race),
/// recovers by centering the stack cleanly on the primary monitor (falling back to index `0`
/// if no monitor is flagged primary). Returns `None` only when `monitors` is empty.
pub fn resolve_monitor_and_place_stack(
    anchor: AnchorRect,
    monitors: &[WorkAreaRect],
    stack_w: f64,
    stack_h: f64,
) -> Option<StackPlacement> {
    if monitors.is_empty() {
        return None;
    }

    if let Some(idx) = select_monitor_for_point((anchor.x, anchor.y), monitors) {
        let work_area = monitors[idx];
        return Some(compute_stack_placement(
            anchor,
            work_area,
            stack_w,
            stack_h,
            work_area.scale_factor,
        ));
    }

    let primary_idx = monitors
        .iter()
        .position(|monitor| monitor.is_primary)
        .unwrap_or(0);
    let primary = monitors[primary_idx];
    let (cx, cy) = primary.center();
    let fallback_anchor = AnchorRect {
        x: cx,
        y: cy,
        width: 0,
        height: 0,
        source: AnchorSource::MonitorCenter,
        space: anchor.space,
    };

    Some(compute_stack_placement(
        fallback_anchor,
        primary,
        stack_w,
        stack_h,
        primary.scale_factor,
    ))
}

/// Computes the exact `CD-10` Quick Shelf Zone-B visible device tab cap `K`:
/// - `>= 1360.0`: `5` (`6` when `!has_team`)
/// - `1200.0..1360.0`: `4` (`5` when `!has_team`)
/// - `1024.0..1200.0`: `3` (`4` when `total_devices <= 4`)
/// - `< 1024.0`: `2` (`3` when `total_devices <= 3`)
pub fn compute_visible_device_cap(
    work_logical_w: f64,
    has_team: bool,
    total_devices: usize,
) -> usize {
    let width = if work_logical_w.is_finite() {
        work_logical_w
    } else {
        0.0
    };

    if width >= 1360.0 {
        if has_team { 5 } else { 6 }
    } else if width >= 1200.0 {
        if has_team { 4 } else { 5 }
    } else if width >= 1024.0 {
        if total_devices <= 4 { 4 } else { 3 }
    } else if total_devices <= 3 {
        3
    } else {
        2
    }
}

/// Places the bottom-docked Quick Shelf centered horizontally and `12px` logical above the bottom
/// edge of the monitor work area containing `cursor_pos` (recovering to the primary monitor if
/// `cursor_pos` falls on a disconnected display).
///
/// Height is `268px` logical when the target monitor work area is `>= 1200px` wide, or `256px`
/// logical when `< 1200px`. Width is `min(work_logical_w - 24px, 1440px)`.
pub fn compute_shelf_placement(
    cursor_pos: (i32, i32),
    monitors: &[WorkAreaRect],
    space: CoordSpace,
    has_team: bool,
    total_devices: usize,
) -> Option<ShelfPlacement> {
    if monitors.is_empty() {
        return None;
    }

    let monitor_index = select_monitor_for_point(cursor_pos, monitors)
        .or_else(|| monitors.iter().position(|monitor| monitor.is_primary))
        .unwrap_or(0);
    let monitor = monitors[monitor_index];

    let scale = sanitize_scale(monitor.scale_factor);
    let unit_scale = unit_scale_for_space(space, scale);

    let work_logical_w = (monitor.width.max(0) as f64) / unit_scale;
    let work_logical_h = (monitor.height.max(0) as f64) / unit_scale;

    let desired_logical_w = (work_logical_w - 2.0 * SHELF_MARGIN_LOGICAL)
        .clamp(1.0, SHELF_MAX_WIDTH_LOGICAL);
    let base_logical_h = if work_logical_w >= SHELF_COMPACT_BREAKPOINT_LOGICAL {
        SHELF_HEIGHT_STANDARD_LOGICAL
    } else {
        SHELF_HEIGHT_COMPACT_LOGICAL
    };
    let desired_logical_h = if work_logical_h > 2.0 * SHELF_MARGIN_LOGICAL {
        base_logical_h.min(work_logical_h - 2.0 * SHELF_MARGIN_LOGICAL)
    } else {
        base_logical_h.min(work_logical_h.max(1.0))
    };

    let margin = (SHELF_MARGIN_LOGICAL * unit_scale).round() as i32;
    let raw_w = (desired_logical_w * unit_scale).round().max(1.0) as i32;
    let raw_h = (desired_logical_h * unit_scale).round().max(1.0) as i32;

    let width = if monitor.width > 0 {
        raw_w.min(monitor.width.saturating_sub(2 * margin).max(1))
    } else {
        raw_w
    };
    let height = if monitor.height > 0 {
        raw_h.min(monitor.height.saturating_sub(2 * margin).max(1))
    } else {
        raw_h
    };

    let min_x = monitor.x.saturating_add(margin);
    let max_x = monitor
        .right()
        .saturating_sub(margin)
        .saturating_sub(width)
        .max(min_x);
    let centered_x = monitor
        .x
        .saturating_add((monitor.width.saturating_sub(width)) / 2);
    let x = centered_x.clamp(min_x, max_x);

    let min_y = monitor.y.saturating_add(margin);
    let y = monitor
        .bottom()
        .saturating_sub(margin)
        .saturating_sub(height)
        .max(min_y);

    let visible_device_cap = compute_visible_device_cap(work_logical_w, has_team, total_devices);

    Some(ShelfPlacement {
        x,
        y,
        width,
        height,
        logical_width: desired_logical_w,
        logical_height: desired_logical_h,
        monitor_index,
        scale_factor: scale,
        visible_device_cap,
    })
}

/// Places the non-activating right-edge Ambient HUD (`ambient-hud`) anchored to the bottom-right
/// of `work_area` with a `16px` logical margin.
pub fn compute_ambient_hud_placement(
    work_area: WorkAreaRect,
    logical_height: f64,
    space: CoordSpace,
) -> OverlayWindowRect {
    let scale = sanitize_scale(work_area.scale_factor);
    let unit_scale = unit_scale_for_space(space, scale);

    let clamped_h = if logical_height.is_finite() {
        logical_height.clamp(AMBIENT_HUD_MIN_HEIGHT_LOGICAL, AMBIENT_HUD_MAX_HEIGHT_LOGICAL)
    } else {
        AMBIENT_HUD_MIN_HEIGHT_LOGICAL
    };
    let margin = (AMBIENT_HUD_MARGIN_LOGICAL * unit_scale).round() as i32;
    let raw_w = (AMBIENT_HUD_WIDTH_LOGICAL * unit_scale).round().max(1.0) as i32;
    let raw_h = (clamped_h * unit_scale).round().max(1.0) as i32;

    let width = if work_area.width > 0 {
        raw_w.min(work_area.width.saturating_sub(2 * margin).max(1))
    } else {
        raw_w
    };
    let height = if work_area.height > 0 {
        raw_h.min(work_area.height.saturating_sub(2 * margin).max(1))
    } else {
        raw_h
    };

    let min_x = work_area.x.saturating_add(margin);
    let min_y = work_area.y.saturating_add(margin);
    let x = work_area
        .right()
        .saturating_sub(margin)
        .saturating_sub(width)
        .max(min_x);
    let y = work_area
        .bottom()
        .saturating_sub(margin)
        .saturating_sub(height)
        .max(min_y);

    OverlayWindowRect {
        x,
        y,
        width,
        height,
        scale_factor: scale,
    }
}

/// Places the ephemeral `shelf-popover` (`+N` Devices picker or `<= 420×340` Quick Look) above
/// `anchor_rect` (or centered above the bottom Quick Shelf when `anchor_rect` is `None`),
/// clamped strictly inside `work_area`.
pub fn compute_shelf_popover_placement(
    anchor_rect: Option<(i32, i32, i32, i32)>,
    work_area: WorkAreaRect,
    logical_w: f64,
    logical_h: f64,
    space: CoordSpace,
) -> OverlayWindowRect {
    let scale = sanitize_scale(work_area.scale_factor);
    let unit_scale = unit_scale_for_space(space, scale);

    let safe_w = if logical_w.is_finite() && logical_w > 0.0 {
        logical_w
    } else {
        SHELF_POPOVER_DEVICES_WIDTH_LOGICAL
    };
    let safe_h = if logical_h.is_finite() && logical_h > 0.0 {
        logical_h
    } else {
        SHELF_POPOVER_DEVICES_HEIGHT_LOGICAL
    };

    let pad = (STACK_EDGE_PAD_LOGICAL * unit_scale).round() as i32;
    let gap = (SHELF_POPOVER_GAP_LOGICAL * unit_scale).round() as i32;
    let raw_w = (safe_w * unit_scale).round().max(1.0) as i32;
    let raw_h = (safe_h * unit_scale).round().max(1.0) as i32;

    let width = if work_area.width > 0 {
        raw_w.min(work_area.width.saturating_sub(2 * pad).max(1))
    } else {
        raw_w
    };
    let height = if work_area.height > 0 {
        raw_h.min(work_area.height.saturating_sub(2 * pad).max(1))
    } else {
        raw_h
    };

    let min_x = work_area.x.saturating_add(pad);
    let max_x = work_area
        .right()
        .saturating_sub(pad)
        .saturating_sub(width)
        .max(min_x);
    let min_y = work_area.y.saturating_add(pad);
    let max_y = work_area
        .bottom()
        .saturating_sub(pad)
        .saturating_sub(height)
        .max(min_y);

    let (x, y) = if let Some((ax, ay, aw, ah)) = anchor_rect {
        let anchor_cx = ax.saturating_add(aw.max(0) / 2);
        let desired_x = anchor_cx.saturating_sub(width / 2);
        let above_y = ay.saturating_sub(gap).saturating_sub(height);
        let below_y = ay.saturating_add(ah.max(0)).saturating_add(gap);
        let chosen_y = if above_y >= min_y {
            above_y.min(max_y)
        } else if below_y <= max_y {
            below_y.max(min_y)
        } else {
            above_y.clamp(min_y, max_y)
        };
        (desired_x.clamp(min_x, max_x), chosen_y)
    } else {
        let work_logical_w = (work_area.width.max(0) as f64) / unit_scale;
        let shelf_h = if work_logical_w >= SHELF_COMPACT_BREAKPOINT_LOGICAL {
            SHELF_HEIGHT_STANDARD_LOGICAL
        } else {
            SHELF_HEIGHT_COMPACT_LOGICAL
        };
        let shelf_clearance =
            ((shelf_h + SHELF_MARGIN_LOGICAL + SHELF_POPOVER_GAP_LOGICAL) * unit_scale).round()
                as i32;
        let centered_x = work_area
            .x
            .saturating_add((work_area.width.saturating_sub(width)) / 2);
        let desired_y = work_area
            .bottom()
            .saturating_sub(shelf_clearance)
            .saturating_sub(height);
        (centered_x.clamp(min_x, max_x), desired_y.clamp(min_y, max_y))
    };

    OverlayWindowRect {
        x,
        y,
        width,
        height,
        scale_factor: scale,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn standard_1080p() -> WorkAreaRect {
        WorkAreaRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040, // 40px taskbar excluded
            scale_factor: 1.0,
            is_primary: true,
        }
    }

    fn caret(x: i32, y: i32, height: i32, space: CoordSpace) -> AnchorRect {
        AnchorRect {
            x,
            y,
            width: 2,
            height,
            source: AnchorSource::TextCaret,
            space,
        }
    }

    #[test]
    fn stack_four_quadrant_flips_and_anchor_edges() {
        let work = standard_1080p();

        // Q1: top-left caret -> BottomRight
        let q1 = compute_stack_placement(
            caret(100, 120, 20, CoordSpace::PhysicalPx),
            work,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            1.0,
        );
        assert_eq!(q1.quadrant, AnchorQuadrant::BottomRight);
        assert!(!q1.quadrant.is_above());
        assert!(!q1.quadrant.is_left());
        assert_eq!(q1.x, 100);
        assert_eq!(q1.y, 120 + 20 + 8);
        assert_eq!(q1.width, 332);
        assert_eq!(q1.height, 426);
        assert_eq!(q1.anchor_edge_y, q1.y);
        assert_eq!(q1.peek_side, PeekSide::Right);

        // Q2: top-right caret -> BottomLeft
        let q2 = compute_stack_placement(
            caret(1860, 120, 20, CoordSpace::PhysicalPx),
            work,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            1.0,
        );
        assert_eq!(q2.quadrant, AnchorQuadrant::BottomLeft);
        assert!(!q2.quadrant.is_above());
        assert!(q2.quadrant.is_left());
        assert_eq!(q2.x, 1860 - 332);
        assert_eq!(q2.y, 148);
        assert_eq!(q2.anchor_edge_y, q2.y);
        assert_eq!(q2.peek_side, PeekSide::Left);

        // Q3: bottom-left caret -> TopRight
        let q3 = compute_stack_placement(
            caret(100, 980, 20, CoordSpace::PhysicalPx),
            work,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            1.0,
        );
        assert_eq!(q3.quadrant, AnchorQuadrant::TopRight);
        assert!(q3.quadrant.is_above());
        assert!(!q3.quadrant.is_left());
        assert_eq!(q3.x, 100);
        assert_eq!(q3.y, 980 - 8 - 426);
        assert_eq!(q3.anchor_edge_y, q3.y + q3.height);
        assert_eq!(q3.anchor_edge_y, 972);
        assert_eq!(q3.peek_side, PeekSide::Right);

        // Q4: bottom-right caret -> TopLeft
        let q4 = compute_stack_placement(
            caret(1860, 980, 20, CoordSpace::PhysicalPx),
            work,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            1.0,
        );
        assert_eq!(q4.quadrant, AnchorQuadrant::TopLeft);
        assert!(q4.quadrant.is_above());
        assert!(q4.quadrant.is_left());
        assert_eq!(q4.x, 1860 - 332);
        assert_eq!(q4.y, 980 - 8 - 426);
        assert_eq!(q4.anchor_edge_y, q4.y + q4.height);
        assert_eq!(q4.peek_side, PeekSide::Left);
    }

    #[test]
    fn mixed_dpi_macos_logical_pt_never_double_scales() {
        // Retina 2x primary (logical 1440x875 below menu bar) + 1x external to the right.
        let retina = WorkAreaRect {
            x: 0,
            y: 25,
            width: 1440,
            height: 850,
            scale_factor: 2.0,
            is_primary: true,
        };
        let ext_1x = WorkAreaRect {
            x: 1440,
            y: 0,
            width: 1920,
            height: 1055,
            scale_factor: 1.0,
            is_primary: false,
        };
        let monitors = [retina, ext_1x];

        // On 2x Retina in LogicalPt space, 332x426 must remain 332x426 (not 664x852!).
        let on_retina = resolve_monitor_and_place_stack(
            caret(400, 200, 18, CoordSpace::LogicalPt),
            &monitors,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
        )
        .expect("retina placement");
        assert_eq!(on_retina.width, 332);
        assert_eq!(on_retina.height, 426);
        assert_eq!(on_retina.x, 400);
        assert_eq!(on_retina.y, 200 + 18 + 8);
        assert_eq!(on_retina.scale_factor, 2.0);
        assert_eq!(on_retina.quadrant, AnchorQuadrant::BottomRight);

        // Near right edge of 1x external monitor.
        let on_ext = resolve_monitor_and_place_stack(
            caret(3340, 1000, 18, CoordSpace::LogicalPt),
            &monitors,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
        )
        .expect("external placement");
        assert_eq!(on_ext.width, 332);
        assert_eq!(on_ext.height, 426);
        assert_eq!(on_ext.quadrant, AnchorQuadrant::TopLeft);
        assert!(on_ext.x >= ext_1x.x + 10);
        assert!(on_ext.x + on_ext.width <= ext_1x.right() - 10);
        assert!(on_ext.y >= ext_1x.y + 10);
        assert!(on_ext.y + on_ext.height <= ext_1x.bottom() - 10);
        assert_eq!(on_ext.scale_factor, 1.0);
    }

    #[test]
    fn mixed_dpi_windows_175_and_100_physical_px_with_negative_coords() {
        // Left secondary display at 100% (negative X & negative Y), primary at 175% (physical 2560x1370).
        let left_100 = WorkAreaRect {
            x: -1920,
            y: -200,
            width: 1920,
            height: 1040,
            scale_factor: 1.0,
            is_primary: false,
        };
        let primary_175 = WorkAreaRect {
            x: 0,
            y: 0,
            width: 2560,
            height: 1370,
            scale_factor: 1.75,
            is_primary: true,
        };
        let monitors = [left_100, primary_175];

        // Primary 175% PhysicalPx scaling: 332*1.75=581, 426*1.75=746 (rounded), gap=14, pad=18.
        let p175 = resolve_monitor_and_place_stack(
            caret(200, 100, 35, CoordSpace::PhysicalPx),
            &monitors,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
        )
        .expect("175% placement");
        assert_eq!(p175.width, (332.0 * 1.75_f64).round() as i32);
        assert_eq!(p175.height, (426.0 * 1.75_f64).round() as i32);
        assert_eq!(p175.x, 200);
        assert_eq!(p175.y, 100 + 35 + (8.0 * 1.75_f64).round() as i32);
        assert_eq!(p175.scale_factor, 1.75);

        // Negative-X & negative-Y monitor: test all 4 corners clamp inside [-1910..-10] x [-190..830].
        let corners = [
            (-1918, -198, AnchorQuadrant::BottomRight),
            (-5, -198, AnchorQuadrant::BottomLeft),
            (-1918, 825, AnchorQuadrant::TopRight),
            (-5, 825, AnchorQuadrant::TopLeft),
        ];
        for (cx, cy, expected_q) in corners {
            let placed = resolve_monitor_and_place_stack(
                caret(cx, cy, 18, CoordSpace::PhysicalPx),
                &monitors,
                STACK_DEFAULT_WIDTH_LOGICAL,
                STACK_MAX_IDLE_HEIGHT_LOGICAL,
            )
            .expect("negative monitor corner");
            assert_eq!(placed.quadrant, expected_q, "corner ({cx}, {cy})");
            assert!(
                placed.x >= left_100.x + 10,
                "x={} < min_x={}",
                placed.x,
                left_100.x + 10
            );
            assert!(
                placed.x + placed.width <= left_100.right() - 10,
                "right={} > max_right={}",
                placed.x + placed.width,
                left_100.right() - 10
            );
            assert!(
                placed.y >= left_100.y + 10,
                "y={} < min_y={}",
                placed.y,
                left_100.y + 10
            );
            assert!(
                placed.y + placed.height <= left_100.bottom() - 10,
                "bottom={} > max_bottom={}",
                placed.y + placed.height,
                left_100.bottom() - 10
            );
        }
    }

    #[test]
    fn preserve_vertical_edge_pins_top_in_q1_q2_and_bottom_in_q3_q4() {
        let work = WorkAreaRect {
            x: 0,
            y: 0,
            width: 2560,
            height: 1370,
            scale_factor: 1.75,
            is_primary: true,
        };

        // Q1 (BottomRight) at 175% PhysicalPx: top edge remains pinned when shrinking and growing.
        let q1 = compute_stack_placement(
            caret(300, 150, 32, CoordSpace::PhysicalPx),
            work,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            1.75,
        );
        assert_eq!(q1.quadrant, AnchorQuadrant::BottomRight);
        let q1_shrunk = preserve_vertical_edge(&q1, work, 174.0, CoordSpace::PhysicalPx);
        assert_eq!(q1_shrunk.y, q1.y);
        assert_eq!(q1_shrunk.height, (174.0 * 1.75_f64).round() as i32);
        assert_eq!(q1_shrunk.anchor_edge_y, q1.anchor_edge_y);

        // Clamp below minimum 120px and above maximum 454px.
        let q1_min = preserve_vertical_edge(&q1, work, 40.0, CoordSpace::PhysicalPx);
        assert_eq!(q1_min.height, (120.0 * 1.75_f64).round() as i32);
        assert_eq!(q1_min.y, q1.y);
        let q1_max = preserve_vertical_edge(&q1, work, 999.0, CoordSpace::PhysicalPx);
        assert_eq!(q1_max.height, (454.0 * 1.75_f64).round() as i32);
        assert_eq!(q1_max.y, q1.y);

        // Q4 (TopLeft) in LogicalPt 2x Retina: bottom edge stays pinned at anchor_edge_y.
        let retina = WorkAreaRect {
            x: 0,
            y: 25,
            width: 1440,
            height: 850,
            scale_factor: 2.0,
            is_primary: true,
        };
        let q4 = compute_stack_placement(
            caret(1390, 820, 18, CoordSpace::LogicalPt),
            retina,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            2.0,
        );
        assert_eq!(q4.quadrant, AnchorQuadrant::TopLeft);
        let q4_shrunk = preserve_vertical_edge(&q4, retina, 174.0, CoordSpace::LogicalPt);
        assert_eq!(q4_shrunk.height, 174);
        assert_eq!(q4_shrunk.y + q4_shrunk.height, q4.anchor_edge_y);
        assert_eq!(q4_shrunk.y, q4.anchor_edge_y - 174);

        // Q2 (BottomLeft) and Q3 (TopRight) edge-pinning verification.
        let q2 = compute_stack_placement(
            caret(2500, 150, 32, CoordSpace::PhysicalPx),
            work,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            1.75,
        );
        assert_eq!(q2.quadrant, AnchorQuadrant::BottomLeft);
        let q2_shrunk = preserve_vertical_edge(&q2, work, 200.0, CoordSpace::PhysicalPx);
        assert_eq!(q2_shrunk.y, q2.y);
        assert_eq!(q2_shrunk.anchor_edge_y, q2.anchor_edge_y);

        let q3 = compute_stack_placement(
            caret(100, 820, 18, CoordSpace::LogicalPt),
            retina,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            2.0,
        );
        assert_eq!(q3.quadrant, AnchorQuadrant::TopRight);
        let q3_shrunk = preserve_vertical_edge(&q3, retina, 150.0, CoordSpace::LogicalPt);
        assert_eq!(q3_shrunk.height, 150);
        assert_eq!(q3_shrunk.y + q3_shrunk.height, q3.anchor_edge_y);

        // Growing back to 454px (with Queue Sub-Bar) keeps bottom edge glued at anchor_edge_y.
        let q4_grown = preserve_vertical_edge(&q4_shrunk, retina, 454.0, CoordSpace::LogicalPt);
        assert_eq!(q4_grown.height, 454);
        assert_eq!(q4_grown.y + q4_grown.height, q4.anchor_edge_y);
    }

    #[test]
    fn left_docked_taskbar_window_center_and_degenerate_scales() {
        // Left-docked 64px taskbar & top 32px panel.
        let inset_work = WorkAreaRect {
            x: 64,
            y: 32,
            width: 1856,
            height: 1048,
            scale_factor: 1.0,
            is_primary: true,
        };
        let near_taskbar = compute_stack_placement(
            AnchorRect {
                x: 66,
                y: 34,
                width: 0,
                height: 16,
                source: AnchorSource::MousePointer,
                space: CoordSpace::PhysicalPx,
            },
            inset_work,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            1.0,
        );
        assert!(near_taskbar.x >= inset_work.x + 10);
        assert!(near_taskbar.y >= inset_work.y + 10);

        // ActiveWindowCenter centers around the active window rect.
        let win_center = compute_stack_placement(
            AnchorRect {
                x: 200,
                y: 100,
                width: 1000,
                height: 700,
                source: AnchorSource::ActiveWindowCenter,
                space: CoordSpace::PhysicalPx,
            },
            inset_work,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            1.0,
        );
        assert_eq!(win_center.x, 200 + 500 - 332 / 2);
        assert_eq!(win_center.y, 100 + 350 - 426 / 2);

        // Degenerate scales (0.0, negative, NaN) never panic or produce zero dimensions.
        for bad_scale in [0.0, -2.0, f64::NAN, f64::INFINITY] {
            let p = compute_stack_placement(
                caret(300, 300, 20, CoordSpace::PhysicalPx),
                inset_work,
                STACK_DEFAULT_WIDTH_LOGICAL,
                STACK_MAX_IDLE_HEIGHT_LOGICAL,
                bad_scale,
            );
            assert!(p.scale_factor >= 0.5 && p.scale_factor.is_finite());
            assert!(p.width > 0 && p.height > 0);
        }
    }

    #[test]
    fn mini_peek_expands_right_and_flips_left_keeping_stack_anchored() {
        let work = standard_1080p();

        // Left side of monitor -> Mini-Peek opens Right.
        let left_stack = compute_stack_placement(
            caret(120, 150, 20, CoordSpace::PhysicalPx),
            work,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            1.0,
        );
        let peek_r = compute_peek_placement(
            &left_stack,
            work,
            PEEK_DEFAULT_WIDTH_LOGICAL,
            CoordSpace::PhysicalPx,
        );
        assert_eq!(peek_r.peek_side, PeekSide::Right);
        assert_eq!(peek_r.peek_width, 260);
        assert_eq!(peek_r.peek_gap, 6);
        assert_eq!(peek_r.expanded_width, 332 + 266);
        assert_eq!(peek_r.expanded_x, left_stack.x);
        assert_eq!(peek_r.expanded_y, left_stack.y);
        assert_eq!(peek_r.expanded_height, left_stack.height);
        assert_eq!(peek_r.stack_offset_x, 0);
        assert_eq!(peek_r.expanded_x + peek_r.stack_offset_x, left_stack.x);

        // Right edge of monitor -> Mini-Peek flips Left, shifting expanded_x left by 266px.
        let right_stack = compute_stack_placement(
            caret(1880, 150, 20, CoordSpace::PhysicalPx),
            work,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            1.0,
        );
        let peek_l = compute_peek_placement(
            &right_stack,
            work,
            PEEK_DEFAULT_WIDTH_LOGICAL,
            CoordSpace::PhysicalPx,
        );
        assert_eq!(peek_l.peek_side, PeekSide::Left);
        assert_eq!(peek_l.peek_width, 260);
        assert_eq!(peek_l.peek_gap, 6);
        assert_eq!(peek_l.expanded_width, 332 + 266);
        assert_eq!(peek_l.stack_offset_x, 266);
        assert_eq!(peek_l.expanded_x, right_stack.x - 266);
        assert_eq!(peek_l.expanded_x + peek_l.stack_offset_x, right_stack.x);

        // 175% PhysicalPx scaling on Mini-Peek.
        let work_175 = WorkAreaRect {
            x: 0,
            y: 0,
            width: 2560,
            height: 1370,
            scale_factor: 1.75,
            is_primary: true,
        };
        let right_175 = compute_stack_placement(
            caret(2500, 150, 32, CoordSpace::PhysicalPx),
            work_175,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            1.75,
        );
        let peek_175 = compute_peek_placement(
            &right_175,
            work_175,
            PEEK_DEFAULT_WIDTH_LOGICAL,
            CoordSpace::PhysicalPx,
        );
        let expected_pw = (260.0 * 1.75_f64).round() as i32;
        let expected_pg = (6.0 * 1.75_f64).round() as i32;
        assert_eq!(peek_175.peek_side, PeekSide::Left);
        assert_eq!(peek_175.peek_width, expected_pw);
        assert_eq!(peek_175.peek_gap, expected_pg);
        assert_eq!(peek_175.stack_offset_x, expected_pw + expected_pg);
        assert_eq!(peek_175.expanded_x + peek_175.stack_offset_x, right_175.x);

        // 2x Retina LogicalPt must NOT double-scale the 260px Mini-Peek.
        let retina = WorkAreaRect {
            x: 0,
            y: 25,
            width: 1440,
            height: 850,
            scale_factor: 2.0,
            is_primary: true,
        };
        let retina_stack = compute_stack_placement(
            caret(1400, 200, 18, CoordSpace::LogicalPt),
            retina,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            2.0,
        );
        let retina_peek = compute_peek_placement(
            &retina_stack,
            retina,
            PEEK_DEFAULT_WIDTH_LOGICAL,
            CoordSpace::LogicalPt,
        );
        assert_eq!(retina_peek.peek_side, PeekSide::Left);
        assert_eq!(retina_peek.peek_width, 260);
        assert_eq!(retina_peek.peek_gap, 6);
        assert_eq!(retina_peek.stack_offset_x, 266);
        assert_eq!(
            retina_peek.expanded_x + retina_peek.stack_offset_x,
            retina_stack.x
        );

        // Negative-X monitor: right-edge stack flips Mini-Peek left without clamping to 0.
        let neg_work = WorkAreaRect {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1040,
            scale_factor: 1.0,
            is_primary: false,
        };
        let neg_stack = compute_stack_placement(
            caret(-30, 200, 20, CoordSpace::PhysicalPx),
            neg_work,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            1.0,
        );
        let neg_peek = compute_peek_placement(
            &neg_stack,
            neg_work,
            PEEK_DEFAULT_WIDTH_LOGICAL,
            CoordSpace::PhysicalPx,
        );
        assert_eq!(neg_peek.peek_side, PeekSide::Left);
        assert!(neg_peek.expanded_x < 0);
        assert!(neg_peek.expanded_x >= neg_work.x + 10);
        assert_eq!(neg_peek.expanded_x + neg_peek.stack_offset_x, neg_stack.x);
    }

    #[test]
    fn disconnected_monitor_recovers_to_primary_center() {
        let secondary = WorkAreaRect {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1040,
            scale_factor: 1.0,
            is_primary: false,
        };
        let primary = standard_1080p();
        let monitors = [secondary, primary];

        assert_eq!(select_monitor_for_point((-500, 300), &monitors), Some(0));
        assert_eq!(select_monitor_for_point((500, 300), &monitors), Some(1));
        assert_eq!(select_monitor_for_point((4200, 500), &monitors), None);
        assert_eq!(select_monitor_for_point((-3500, 500), &monitors), None);

        // Stale anchor from disconnected monitor at (4200, 500) centers on primary (index 1).
        let recovered = resolve_monitor_and_place_stack(
            caret(4200, 500, 20, CoordSpace::PhysicalPx),
            &monitors,
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
        )
        .expect("recovered placement");
        assert_eq!(recovered.x, (1920 - 332) / 2);
        assert_eq!(recovered.y, (1040 - 426) / 2);
        assert_eq!(recovered.quadrant, AnchorQuadrant::BottomRight);

        // Empty monitor list returns None.
        assert!(resolve_monitor_and_place_stack(
            caret(100, 100, 20, CoordSpace::PhysicalPx),
            &[],
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
        )
        .is_none());
    }

    #[test]
    fn cd10_visible_device_cap_all_breakpoints() {
        // >= 1360: 5 (with team), 6 (without team)
        for devices in [3, 4, 12, 50] {
            assert_eq!(compute_visible_device_cap(1440.0, true, devices), 5);
            assert_eq!(compute_visible_device_cap(1360.0, true, devices), 5);
            assert_eq!(compute_visible_device_cap(1440.0, false, devices), 6);
            assert_eq!(compute_visible_device_cap(1360.0, false, devices), 6);
        }

        // 1200..1360: 4 (with team), 5 (without team)
        for devices in [3, 4, 12, 50] {
            assert_eq!(compute_visible_device_cap(1359.9, true, devices), 4);
            assert_eq!(compute_visible_device_cap(1200.0, true, devices), 4);
            assert_eq!(compute_visible_device_cap(1359.9, false, devices), 5);
            assert_eq!(compute_visible_device_cap(1200.0, false, devices), 5);
        }

        // 1024..1200: 4 if <=4 devices, else 3 (regardless of has_team)
        for has_team in [true, false] {
            assert_eq!(compute_visible_device_cap(1199.9, has_team, 3), 4);
            assert_eq!(compute_visible_device_cap(1024.0, has_team, 4), 4);
            assert_eq!(compute_visible_device_cap(1199.9, has_team, 5), 3);
            assert_eq!(compute_visible_device_cap(1024.0, has_team, 12), 3);
            assert_eq!(compute_visible_device_cap(1024.0, has_team, 50), 3);
        }

        // < 1024: 3 if <=3 devices, else 2 (regardless of has_team)
        for has_team in [true, false] {
            assert_eq!(compute_visible_device_cap(1023.9, has_team, 3), 3);
            assert_eq!(compute_visible_device_cap(728.0, has_team, 3), 3);
            assert_eq!(compute_visible_device_cap(1023.9, has_team, 4), 2);
            assert_eq!(compute_visible_device_cap(728.0, has_team, 4), 2);
            assert_eq!(compute_visible_device_cap(728.0, has_team, 12), 2);
            assert_eq!(compute_visible_device_cap(728.0, has_team, 50), 2);
        }
    }

    #[test]
    fn quick_shelf_placement_heights_centering_multi_monitor_and_fallback() {
        let left_compact = WorkAreaRect {
            x: -1024,
            y: 0,
            width: 1024,
            height: 728,
            scale_factor: 1.0,
            is_primary: false,
        };
        let primary_ultrawide = WorkAreaRect {
            x: 0,
            y: 0,
            width: 2560,
            height: 1400,
            scale_factor: 1.0,
            is_primary: true,
        };
        let monitors = [left_compact, primary_ultrawide];

        // Cursor on compact left monitor (<1200px) -> 256px tall, 1000px wide, cap=4 for 4 devs.
        let s_left = compute_shelf_placement(
            (-400, 300),
            &monitors,
            CoordSpace::PhysicalPx,
            true,
            4,
        )
        .expect("left shelf");
        assert_eq!(s_left.monitor_index, 0);
        assert_eq!(s_left.logical_width, 1000.0);
        assert_eq!(s_left.logical_height, 256.0);
        assert_eq!(s_left.width, 1000);
        assert_eq!(s_left.height, 256);
        assert_eq!(s_left.x, -1024 + 12);
        assert_eq!(s_left.y, 728 - 12 - 256);
        assert_eq!(s_left.visible_device_cap, 4);

        // Cursor on ultrawide primary (>=1200px) -> 268px tall, capped to 1440px wide, centered.
        let s_main = compute_shelf_placement(
            (800, 500),
            &monitors,
            CoordSpace::PhysicalPx,
            false,
            12,
        )
        .expect("primary shelf");
        assert_eq!(s_main.monitor_index, 1);
        assert_eq!(s_main.logical_width, 1440.0);
        assert_eq!(s_main.logical_height, 268.0);
        assert_eq!(s_main.width, 1440);
        assert_eq!(s_main.height, 268);
        assert_eq!(s_main.x, (2560 - 1440) / 2);
        assert_eq!(s_main.y, 1400 - 12 - 268);
        assert_eq!(s_main.visible_device_cap, 6);

        // Disconnected monitor cursor falls back to primary (index 1).
        let s_fallback = compute_shelf_placement(
            (9999, 9999),
            &monitors,
            CoordSpace::PhysicalPx,
            true,
            12,
        )
        .expect("fallback shelf");
        assert_eq!(s_fallback.monitor_index, 1);
        assert_eq!(s_fallback.visible_device_cap, 5);
        assert_eq!(s_fallback.height, 268);

        // Windows 175% PhysicalPx: physical 2100px = 1200px logical -> 268px logical -> 469px physical.
        let win_175 = [WorkAreaRect {
            x: 0,
            y: 0,
            width: 2100,
            height: 1200,
            scale_factor: 1.75,
            is_primary: true,
        }];
        let s_175 = compute_shelf_placement(
            (500, 500),
            &win_175,
            CoordSpace::PhysicalPx,
            true,
            50,
        )
        .expect("175% shelf");
        assert_eq!(s_175.logical_height, 268.0);
        assert_eq!(s_175.height, (268.0 * 1.75_f64).round() as i32);
        assert_eq!(s_175.visible_device_cap, 4);
        assert_eq!(
            s_175.y,
            1200 - (12.0 * 1.75_f64).round() as i32 - s_175.height
        );

        // macOS Retina 2x LogicalPt: 1440x875 logical -> 1416x268 logical, scale_factor=2.0.
        let mac_2x = [WorkAreaRect {
            x: 0,
            y: 25,
            width: 1440,
            height: 850,
            scale_factor: 2.0,
            is_primary: true,
        }];
        let s_mac = compute_shelf_placement(
            (700, 400),
            &mac_2x,
            CoordSpace::LogicalPt,
            true,
            12,
        )
        .expect("mac shelf");
        assert_eq!(s_mac.width, 1416);
        assert_eq!(s_mac.height, 268);
        assert_eq!(s_mac.x, 12);
        assert_eq!(s_mac.y, 25 + 850 - 12 - 268);
        assert_eq!(s_mac.scale_factor, 2.0);
        assert_eq!(s_mac.visible_device_cap, 5);

        // Exact 1199px vs 1200px height breakpoint & 728px min viewport.
        let w1199 = [WorkAreaRect {
            x: 0,
            y: 0,
            width: 1199,
            height: 768,
            scale_factor: 1.0,
            is_primary: true,
        }];
        let s1199 =
            compute_shelf_placement((100, 100), &w1199, CoordSpace::PhysicalPx, true, 12)
                .expect("1199px shelf");
        assert_eq!(s1199.logical_height, 256.0);
        assert_eq!(s1199.logical_width, 1175.0);
        assert_eq!(s1199.visible_device_cap, 3);

        let w1200 = [WorkAreaRect {
            x: 0,
            y: 0,
            width: 1200,
            height: 768,
            scale_factor: 1.0,
            is_primary: true,
        }];
        let s1200 =
            compute_shelf_placement((100, 100), &w1200, CoordSpace::PhysicalPx, true, 12)
                .expect("1200px shelf");
        assert_eq!(s1200.logical_height, 268.0);
        assert_eq!(s1200.logical_width, 1176.0);
        assert_eq!(s1200.visible_device_cap, 4);

        let w728 = [WorkAreaRect {
            x: 0,
            y: 0,
            width: 728,
            height: 540,
            scale_factor: 1.0,
            is_primary: false,
        }];
        let s728 =
            compute_shelf_placement((9999, 9999), &w728, CoordSpace::PhysicalPx, true, 3)
                .expect("728px fallback shelf");
        assert_eq!(s728.monitor_index, 0);
        assert_eq!(s728.logical_height, 256.0);
        assert_eq!(s728.logical_width, 704.0);
        assert_eq!(s728.visible_device_cap, 3);

        // Empty monitor slice returns None.
        assert!(compute_shelf_placement((0, 0), &[], CoordSpace::PhysicalPx, false, 3).is_none());
    }

    #[test]
    fn serde_round_trip_and_snake_case_enums() {
        let anchor = AnchorRect {
            x: 42,
            y: -12,
            width: 2,
            height: 20,
            source: AnchorSource::TextCaret,
            space: CoordSpace::LogicalPt,
        };
        let json = serde_json::to_string(&anchor).expect("serialize anchor");
        assert!(json.contains("\"text_caret\""));
        assert!(json.contains("\"logical_pt\""));
        let decoded: AnchorRect = serde_json::from_str(&json).expect("deserialize anchor");
        assert_eq!(decoded, anchor);

        let placement = compute_stack_placement(
            anchor,
            WorkAreaRect {
                x: 0,
                y: 0,
                width: 1440,
                height: 875,
                scale_factor: 2.0,
                is_primary: true,
            },
            STACK_DEFAULT_WIDTH_LOGICAL,
            STACK_MAX_IDLE_HEIGHT_LOGICAL,
            2.0,
        );
        let p_json = serde_json::to_string(&placement).expect("serialize placement");
        assert!(p_json.contains("\"bottom_right\""));
        assert!(p_json.contains("\"right\""));
        let p_decoded: StackPlacement =
            serde_json::from_str(&p_json).expect("deserialize placement");
        assert_eq!(p_decoded, placement);
    }

    #[test]
    fn ambient_hud_and_shelf_popover_placements_clamp_and_respect_dpi() {
        let work_1080 = standard_1080p();
        let hud = compute_ambient_hud_placement(work_1080, 220.0, CoordSpace::PhysicalPx);
        assert_eq!(hud.width, 352);
        assert_eq!(hud.height, 220);
        assert_eq!(hud.x, 1920 - 16 - 352);
        assert_eq!(hud.y, 1040 - 16 - 220);

        // Retina 2x LogicalPt never double-scales Ambient HUD
        let retina = WorkAreaRect {
            x: 0,
            y: 25,
            width: 1440,
            height: 850,
            scale_factor: 2.0,
            is_primary: true,
        };
        let hud_mac = compute_ambient_hud_placement(retina, 900.0, CoordSpace::LogicalPt);
        assert_eq!(hud_mac.width, 352);
        assert_eq!(hud_mac.height, 560); // clamped to AMBIENT_HUD_MAX_HEIGHT_LOGICAL
        assert_eq!(hud_mac.x, 1440 - 16 - 352);
        assert_eq!(hud_mac.y, 25 + 850 - 16 - 560);
        assert_eq!(hud_mac.scale_factor, 2.0);

        // Shelf popover opens centered above anchor and clamps inside edges
        let pop_anchored = compute_shelf_popover_placement(
            Some((1800, 780, 80, 32)),
            work_1080,
            SHELF_POPOVER_QUICK_LOOK_WIDTH_LOGICAL,
            SHELF_POPOVER_QUICK_LOOK_HEIGHT_LOGICAL,
            CoordSpace::PhysicalPx,
        );
        assert_eq!(pop_anchored.width, 420);
        assert_eq!(pop_anchored.height, 340);
        assert_eq!(pop_anchored.x, 1920 - 10 - 420);
        assert_eq!(pop_anchored.y, 780 - 10 - 340);

        // Unanchored shelf popover centers above the bottom Quick Shelf
        let pop_default = compute_shelf_popover_placement(
            None,
            work_1080,
            SHELF_POPOVER_DEVICES_WIDTH_LOGICAL,
            SHELF_POPOVER_DEVICES_HEIGHT_LOGICAL,
            CoordSpace::PhysicalPx,
        );
        assert_eq!(pop_default.width, 320);
        assert_eq!(pop_default.height, 400);
        assert_eq!(pop_default.x, (1920 - 320) / 2);
        assert_eq!(pop_default.y, 1040 - (268 + 12 + 10) - 400);
    }
}
