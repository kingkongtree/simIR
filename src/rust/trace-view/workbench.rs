// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Headless direct-manipulation workbench interaction controller (TOOL-07 backend).
//!
//! Owns client-side viewport/selection/bookmark/breakpoint transitions and validates
//! bounds and invariants; raw evidence visibility is mandatory. All operations are pure
//! state-machine logic with stable `TraceError` codes so the v0.7.1 frontend only renders
//! and forwards user gestures.

use crate::filter::TraceFilter;
use crate::schema::{
    Bookmark, BreakpointSpec, BreakpointStatus, ErrorCode, SelectionSpec, SeqRange, TraceError,
    ViewSpec, ViewportState, WorkbenchState,
};

pub const MAX_PINNED_LANES: usize = 64;
pub const MAX_BOX_EVENTS: usize = 4096;
pub const MAX_BOOKMARKS: usize = 256;
pub const MAX_BREAKPOINTS: usize = 1024;

/// Mutable workbench interaction state with validated transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkbenchController {
    state: WorkbenchState,
}

impl WorkbenchController {
    /// Create a workbench for a session and initial view. Raw evidence starts visible.
    pub fn new(session: impl Into<String>, view: ViewSpec) -> Self {
        Self {
            state: WorkbenchState {
                session: session.into(),
                view,
                viewport: ViewportState::default(),
                selection: SelectionSpec::default(),
                raw_visible: true,
                pinned_lanes: Vec::new(),
                bookmarks: Vec::new(),
                breakpoints: Vec::new(),
            },
        }
    }

    pub fn state(&self) -> &WorkbenchState {
        &self.state
    }

    pub fn snapshot(&self) -> WorkbenchState {
        self.state.clone()
    }

    pub fn to_json(&self) -> String {
        self.state.to_json()
    }

    /// Validate and apply a viewport update (timeline range, lanes, follow-live).
    pub fn set_viewport(
        &mut self,
        mut viewport: ViewportState,
    ) -> Result<ViewportState, TraceError> {
        validate_range(viewport.seq, "viewport")?;
        if viewport
            .clock_domain
            .as_deref()
            .is_some_and(|c| c.trim().is_empty())
        {
            return Err(err(
                ErrorCode::InvalidArgument,
                "viewport clock_domain must not be empty",
                "omit clock_domain or pass a non-empty clock domain name",
            ));
        }
        viewport.lanes.retain(|lane| !lane.trim().is_empty());
        if viewport.lanes.len() > MAX_PINNED_LANES {
            return Err(err(
                ErrorCode::BudgetExceeded,
                format!("viewport lanes exceed {MAX_PINNED_LANES}"),
                "narrow the lane set before applying the viewport",
            ));
        }
        sort_dedup(&mut viewport.lanes);
        self.state.viewport = viewport.clone();
        Ok(viewport)
    }

    /// Drag-select an inclusive seq range; returns a raw-evidence-retaining selection.
    pub fn drag_select(&mut self, from: u64, to: u64) -> Result<SelectionSpec, TraceError> {
        if from > to {
            return Err(err(
                ErrorCode::InvalidArgument,
                format!("drag selection start {from} is after end {to}"),
                "drag forward or normalize the range before committing",
            ));
        }
        let selection = SelectionSpec {
            seq: Some(SeqRange {
                from: Some(from),
                to: Some(to),
            }),
            label: Some("drag-select".into()),
            raw_required: true,
            ..SelectionSpec::default()
        };
        self.state.selection = selection.clone();
        Ok(selection)
    }

    /// Box-select explicit event seqs: deduplicated, sorted, bounded, raw evidence required.
    pub fn box_select(&mut self, seqs: &[u64]) -> Result<SelectionSpec, TraceError> {
        if seqs.is_empty() {
            return Err(err(
                ErrorCode::InvalidArgument,
                "box selection is empty",
                "include at least one event seq or clear the selection",
            ));
        }
        if seqs.len() > MAX_BOX_EVENTS {
            return Err(err(
                ErrorCode::BudgetExceeded,
                format!("box selection exceeds {MAX_BOX_EVENTS} events"),
                "refine with a filter selection instead of pinning every event",
            ));
        }
        let mut event_seqs = seqs.to_vec();
        event_seqs.sort_unstable();
        event_seqs.dedup();
        let from = event_seqs.first().copied().unwrap_or(0);
        let to = event_seqs.last().copied().unwrap_or(0);
        let selection = SelectionSpec {
            seq: Some(SeqRange {
                from: Some(from),
                to: Some(to),
            }),
            event_seqs,
            label: Some("box-select".into()),
            raw_required: true,
            ..SelectionSpec::default()
        };
        self.state.selection = selection.clone();
        Ok(selection)
    }

    /// Select all events matching a structured filter without materializing event seqs.
    pub fn select_all_matching(
        &mut self,
        filter: TraceFilter,
        label: Option<String>,
    ) -> SelectionSpec {
        let selection = SelectionSpec {
            seq: self.state.viewport.seq,
            filter,
            label: label.or_else(|| Some("select-all-matching".into())),
            raw_required: true,
            ..SelectionSpec::default()
        };
        self.state.selection = selection.clone();
        selection
    }

    /// Clear selection while preserving raw-evidence retention.
    pub fn clear_selection(&mut self) -> SelectionSpec {
        let selection = SelectionSpec::default();
        self.state.selection = selection.clone();
        selection
    }

    /// Pin a track/lane for stable spatial layout.
    pub fn pin_lane(&mut self, lane: &str) -> Result<(), TraceError> {
        if lane.trim().is_empty() {
            return Err(err(
                ErrorCode::InvalidArgument,
                "lane id must not be empty",
                "pass a valid lane or track id",
            ));
        }
        if self.state.pinned_lanes.iter().any(|l| l == lane) {
            return Ok(());
        }
        if self.state.pinned_lanes.len() >= MAX_PINNED_LANES {
            return Err(err(
                ErrorCode::BudgetExceeded,
                format!("pinned lanes exceed {MAX_PINNED_LANES}"),
                "unpin a lane first",
            ));
        }
        self.state.pinned_lanes.push(lane.to_string());
        Ok(())
    }

    pub fn unpin_lane(&mut self, lane: &str) -> bool {
        let before = self.state.pinned_lanes.len();
        self.state.pinned_lanes.retain(|l| l != lane);
        before != self.state.pinned_lanes.len()
    }

    /// Add a spatial bookmark; ids are unique and bounded.
    pub fn add_bookmark(
        &mut self,
        id: &str,
        label: &str,
        seq: u64,
        lane: Option<&str>,
    ) -> Result<Bookmark, TraceError> {
        if id.trim().is_empty() || label.trim().is_empty() {
            return Err(err(
                ErrorCode::InvalidArgument,
                "bookmark id and label must not be empty",
                "provide a short id and human-readable label",
            ));
        }
        if self.state.bookmarks.iter().any(|b| b.id == id) {
            return Err(err(
                ErrorCode::InvalidArgument,
                format!("bookmark id {id} already exists"),
                "use a new bookmark id or remove the existing one",
            ));
        }
        if self.state.bookmarks.len() >= MAX_BOOKMARKS {
            return Err(err(
                ErrorCode::BudgetExceeded,
                format!("bookmarks exceed {MAX_BOOKMARKS}"),
                "remove an old bookmark first",
            ));
        }
        let bookmark = Bookmark {
            id: id.to_string(),
            label: label.to_string(),
            seq,
            lane: lane.map(str::to_string),
        };
        self.state.bookmarks.push(bookmark.clone());
        Ok(bookmark)
    }

    pub fn remove_bookmark(&mut self, id: &str) -> Result<Bookmark, TraceError> {
        let Some(pos) = self.state.bookmarks.iter().position(|b| b.id == id) else {
            return Err(err(
                ErrorCode::NoEvidence,
                format!("bookmark not found: {id}"),
                "list workspace bookmarks or add a bookmark first",
            ));
        };
        Ok(self.state.bookmarks.remove(pos))
    }

    /// Jump viewport to a bookmark's seq while preserving pinned layout; follow-live off.
    pub fn jump_to_bookmark(&mut self, id: &str) -> Result<ViewportState, TraceError> {
        let Some(bookmark) = self.state.bookmarks.iter().find(|b| b.id == id).cloned() else {
            return Err(err(
                ErrorCode::NoEvidence,
                format!("bookmark not found: {id}"),
                "list workspace bookmarks or add a bookmark first",
            ));
        };
        self.state.viewport.seq = Some(SeqRange {
            from: Some(bookmark.seq),
            to: Some(bookmark.seq),
        });
        self.state.viewport.follow_live = false;
        Ok(self.state.viewport.clone())
    }

    /// Stage a dragged breakpoint as pending (optimistic local state).
    pub fn stage_breakpoint(&mut self, id: &str, addr: u64) -> Result<BreakpointSpec, TraceError> {
        if id.trim().is_empty() {
            return Err(err(
                ErrorCode::InvalidArgument,
                "breakpoint id must not be empty",
                "provide a unique breakpoint id",
            ));
        }
        if self.state.breakpoints.iter().any(|b| b.id == id) {
            return Err(err(
                ErrorCode::InvalidArgument,
                format!("breakpoint id {id} already exists"),
                "use a new id or remove the old breakpoint",
            ));
        }
        if self.state.breakpoints.len() >= MAX_BREAKPOINTS {
            return Err(err(
                ErrorCode::BudgetExceeded,
                format!("breakpoints exceed {MAX_BREAKPOINTS}"),
                "remove an old breakpoint first",
            ));
        }
        let spec = BreakpointSpec {
            id: id.to_string(),
            addr,
            status: BreakpointStatus::Pending,
        };
        self.state.breakpoints.push(spec.clone());
        Ok(spec)
    }

    /// Confirm or reject a pending staged breakpoint after backend ack/rollback.
    pub fn confirm_breakpoint(
        &mut self,
        id: &str,
        applied: bool,
    ) -> Result<BreakpointSpec, TraceError> {
        let Some(spec) = self.state.breakpoints.iter_mut().find(|b| b.id == id) else {
            return Err(err(
                ErrorCode::NoEvidence,
                format!("breakpoint not found: {id}"),
                "stage a breakpoint before confirming it",
            ));
        };
        if spec.status != BreakpointStatus::Pending {
            return Err(err(
                ErrorCode::InvalidState,
                format!("breakpoint {id} is already {}", spec.status.name()),
                "only pending breakpoints can be confirmed",
            ));
        }
        spec.status = if applied {
            BreakpointStatus::Applied
        } else {
            BreakpointStatus::Rejected
        };
        Ok(spec.clone())
    }

    pub fn remove_breakpoint(&mut self, id: &str) -> Result<BreakpointSpec, TraceError> {
        let Some(pos) = self.state.breakpoints.iter().position(|b| b.id == id) else {
            return Err(err(
                ErrorCode::NoEvidence,
                format!("breakpoint not found: {id}"),
                "list workspace breakpoints or stage one first",
            ));
        };
        Ok(self.state.breakpoints.remove(pos))
    }

    /// Restore a serialized workspace snapshot, validating invariants and bounds.
    pub fn restore(state: WorkbenchState) -> Result<Self, TraceError> {
        if !state.raw_visible {
            return Err(err(
                ErrorCode::NotAllowed,
                "raw evidence visibility cannot be disabled",
                "set raw_visible=true; summaries never replace raw evidence",
            ));
        }
        validate_range(state.viewport.seq, "viewport")?;
        validate_range(state.selection.seq, "selection")?;
        if !state.selection.raw_required {
            return Err(err(
                ErrorCode::NotAllowed,
                "selection raw_required must remain true",
                "keep raw_required=true so every selection drills to raw evidence",
            ));
        }
        if state.pinned_lanes.len() > MAX_PINNED_LANES
            || state.bookmarks.len() > MAX_BOOKMARKS
            || state.breakpoints.len() > MAX_BREAKPOINTS
            || state.selection.event_seqs.len() > MAX_BOX_EVENTS
        {
            return Err(err(
                ErrorCode::BudgetExceeded,
                "workspace state exceeds bounds",
                "trim lanes/bookmarks/breakpoints/events before restoring",
            ));
        }
        Ok(Self { state })
    }
}

fn validate_range(range: Option<SeqRange>, what: &str) -> Result<(), TraceError> {
    if let Some(range) = range
        && let (Some(from), Some(to)) = (range.from, range.to)
        && from > to
    {
        return Err(err(
            ErrorCode::InvalidArgument,
            format!("{what} seq range start {from} is after end {to}"),
            "normalize the range so from <= to",
        ));
    }
    Ok(())
}

fn sort_dedup(values: &mut Vec<String>) {
    values.sort();
    values.dedup();
}

fn err(code: ErrorCode, message: impl Into<String>, hint: impl Into<String>) -> TraceError {
    TraceError::new(code, message).with_hint(hint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::ViewKind;

    fn view() -> ViewSpec {
        ViewSpec {
            view: ViewKind::Timeline,
            title: "timeline view".into(),
            selection: SelectionSpec::default(),
            params: std::collections::BTreeMap::new(),
        }
    }

    #[test]
    fn viewport_and_drag_selection_validate_ranges_and_bounds() {
        let mut ctrl = WorkbenchController::new("demo", view());
        let viewport = ctrl
            .set_viewport(ViewportState {
                clock_domain: Some("step".into()),
                seq: Some(SeqRange {
                    from: Some(10),
                    to: Some(20),
                }),
                lanes: vec!["b".into(), "a".into(), "a".into()],
                follow_live: true,
            })
            .unwrap();
        assert_eq!(viewport.lanes, vec!["a".to_string(), "b".to_string()]);
        let bad = ctrl
            .set_viewport(ViewportState {
                seq: Some(SeqRange {
                    from: Some(30),
                    to: Some(20),
                }),
                ..ViewportState::default()
            })
            .unwrap_err();
        assert_eq!(bad.code, ErrorCode::InvalidArgument);
        let selection = ctrl.drag_select(5, 9).unwrap();
        assert_eq!(selection.seq.unwrap().from, Some(5));
        assert!(selection.raw_required);
        assert_eq!(selection.label.as_deref(), Some("drag-select"));
        assert_eq!(
            ctrl.drag_select(9, 5).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn box_select_dedups_sorts_bounds_and_select_all_uses_filter() {
        let mut ctrl = WorkbenchController::new("demo", view());
        let selection = ctrl.box_select(&[7, 2, 7, 5]).unwrap();
        assert_eq!(selection.event_seqs, vec![2, 5, 7]);
        assert_eq!(selection.seq.unwrap().from, Some(2));
        assert_eq!(selection.seq.unwrap().to, Some(7));
        assert!(selection.raw_required);
        assert_eq!(
            ctrl.box_select(&[]).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        let too_many: Vec<u64> = (0..=MAX_BOX_EVENTS as u64).collect();
        assert_eq!(
            ctrl.box_select(&too_many).unwrap_err().code,
            ErrorCode::BudgetExceeded
        );
        let filter = TraceFilter {
            sample: 2,
            ..TraceFilter::default()
        };
        let all = ctrl.select_all_matching(filter, Some("traps".into()));
        assert!(all.event_seqs.is_empty());
        assert_eq!(all.label.as_deref(), Some("traps"));
        assert!(all.raw_required);
        let cleared = ctrl.clear_selection();
        assert!(cleared.raw_required);
        assert!(cleared.event_seqs.is_empty());
    }

    #[test]
    fn lanes_and_bookmarks_keep_spatial_memory() {
        let mut ctrl = WorkbenchController::new("demo", view());
        ctrl.pin_lane("hart0").unwrap();
        ctrl.pin_lane("hart0").unwrap();
        assert_eq!(ctrl.snapshot().pinned_lanes, vec!["hart0"]);
        assert!(ctrl.unpin_lane("hart0"));
        assert!(!ctrl.unpin_lane("hart0"));
        let bookmark = ctrl.add_bookmark("b1", "boot", 42, Some("hart0")).unwrap();
        assert_eq!(bookmark.seq, 42);
        assert_eq!(
            ctrl.add_bookmark("b1", "dup", 1, None).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        let viewport = ctrl.jump_to_bookmark("b1").unwrap();
        assert_eq!(viewport.seq.unwrap().from, Some(42));
        assert!(!viewport.follow_live);
        assert_eq!(
            ctrl.jump_to_bookmark("missing").unwrap_err().code,
            ErrorCode::NoEvidence
        );
        ctrl.remove_bookmark("b1").unwrap();
        assert!(ctrl.snapshot().bookmarks.is_empty());
    }

    #[test]
    fn breakpoint_lifecycle_is_optimistic_then_confirmed_or_rejected() {
        let mut ctrl = WorkbenchController::new("demo", view());
        let staged = ctrl.stage_breakpoint("bp1", 0x8000_0000).unwrap();
        assert_eq!(staged.status, BreakpointStatus::Pending);
        assert_eq!(
            ctrl.stage_breakpoint("bp1", 1).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        let rejected = ctrl.confirm_breakpoint("bp1", false).unwrap();
        assert_eq!(rejected.status, BreakpointStatus::Rejected);
        assert_eq!(
            ctrl.confirm_breakpoint("bp1", true).unwrap_err().code,
            ErrorCode::InvalidState
        );
        ctrl.stage_breakpoint("bp2", 0x1000).unwrap();
        let applied = ctrl.confirm_breakpoint("bp2", true).unwrap();
        assert_eq!(applied.status, BreakpointStatus::Applied);
        ctrl.remove_breakpoint("bp2").unwrap();
        assert_eq!(
            ctrl.remove_breakpoint("bp2").unwrap_err().code,
            ErrorCode::NoEvidence
        );
    }

    #[test]
    fn workspace_restore_rejects_hidden_raw_evidence_and_oversized_state() {
        let mut ctrl = WorkbenchController::new("demo", view());
        ctrl.drag_select(0, 3).unwrap();
        ctrl.add_bookmark("b1", "boot", 1, None).unwrap();
        ctrl.stage_breakpoint("bp1", 0x1000).unwrap();
        let snapshot = ctrl.snapshot();
        let restored = WorkbenchController::restore(snapshot.clone()).unwrap();
        assert_eq!(restored.to_json(), ctrl.to_json());
        assert!(restored.to_json().contains("\"raw_visible\":true"));
        let mut hidden = snapshot.clone();
        hidden.raw_visible = false;
        assert_eq!(
            WorkbenchController::restore(hidden).unwrap_err().code,
            ErrorCode::NotAllowed
        );
        let mut relaxed = snapshot;
        relaxed.selection.raw_required = false;
        assert_eq!(
            WorkbenchController::restore(relaxed).unwrap_err().code,
            ErrorCode::NotAllowed
        );
    }
}
