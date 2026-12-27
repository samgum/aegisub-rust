//! Authoritative 3-way merge synchronization engine, per-user inverse-op Undo stack,
//! and split-brain-safe host failover state machine.
//!
//! Matches upstream `samgum/Aegisub` (`src/collab_engine.h`, `src/collab_engine.cpp`, `src/collab_undo.h`).

use crate::permissions::{can_modify_locked_line, check_op_allowed, OpKind, Role, RoomPolicy, PERM_NONE};
use crate::state::{
    apply_ops, compute_document_hash, describe_field_mask, fields_equal_on_mask, DialogueSnapshot,
    DocumentShadow, FieldMask, SyncOp,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

/// Maximum number of committed revisions retained for 3-way merge resolution.
pub const MAX_REVISION_HISTORY: usize = 500;

/// Default maximum depth for the per-user collaborative Undo/Redo stack.
pub const DEFAULT_UNDO_MAX_DEPTH: usize = 100;

/// Minimum allowed Undo stack depth.
pub const MIN_UNDO_MAX_DEPTH: usize = 2;

/// Maximum automatic host failover claim attempts per outage.
pub const MAX_FAILOVER_CLAIM_ATTEMPTS: u32 = 5;

/// Maximum automatic transport reconnection attempts before giving up.
pub const MAX_RECONNECT_ATTEMPTS: u32 = 15;

/// Minimal identity & permissions descriptor used by merge/failover validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerIdentity {
    pub peer_id: u32,
    pub role: Role,
    pub perm_mask: u32,
    pub is_host: bool,
    pub pending_approval: bool,
}

impl Default for PeerIdentity {
    fn default() -> Self {
        Self {
            peer_id: 0,
            role: Role::Viewer,
            perm_mask: PERM_NONE,
            is_host: false,
            pending_approval: false,
        }
    }
}

/// Full room member record including presence and display metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberInfo {
    pub peer_id: u32,
    pub nickname: String,
    pub color_rgb: [u8; 3],
    pub role: Role,
    pub perm_mask: u32,
    pub active_uid: u64,
    pub active_row: i32,
    pub video_ms: i32,
    pub is_self: bool,
    pub is_host: bool,
    pub pending_approval: bool,
    pub invite_id: i64,
}

impl Default for MemberInfo {
    fn default() -> Self {
        Self {
            peer_id: 0,
            nickname: String::new(),
            color_rgb: [79, 140, 255],
            role: Role::Viewer,
            perm_mask: PERM_NONE,
            active_uid: 0,
            active_row: -1,
            video_ms: -1,
            is_self: false,
            is_host: false,
            pending_approval: false,
            invite_id: 0,
        }
    }
}

impl MemberInfo {
    pub fn identity(&self) -> PeerIdentity {
        PeerIdentity {
            peer_id: self.peer_id,
            role: self.role,
            perm_mask: self.perm_mask,
            is_host: self.is_host,
            pending_approval: self.pending_approval,
        }
    }
}

impl From<&MemberInfo> for PeerIdentity {
    fn from(m: &MemberInfo) -> Self {
        m.identity()
    }
}

/// Mandatory line lock entry binding a line's SyncUID to an owner peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LineLock {
    pub line_uid: u64,
    pub owner_peer_id: u32,
}

/// Classification of proposal rejection / merge conflict outcomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ConflictKind {
    None,
    PermissionOrLockDenied,
    StaleBaseRev,
    DeletedRemotely,
    ModifiedRemotelyBeforeDelete,
    SameFieldConcurrentEdit,
    ConcurrentTableEdit,
}

impl Default for ConflictKind {
    fn default() -> Self {
        Self::None
    }
}

/// Structured conflict details returned when a concurrent edit cannot be losslessly merged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldConflict {
    pub uid: u64,
    pub conflicting_fields: FieldMask,
    pub other_author_id: u32,
    pub other_rev: u64,
    pub local_preview: String,
    pub remote_preview: String,
}

/// Historical committed revision stored in the Host's 500-revision ring buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionRecord {
    pub rev: u64,
    pub author_peer_id: u32,
    pub ops: Vec<SyncOp>,
}

/// Result of evaluating a peer's proposed operations against the authoritative host state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeOutcome {
    pub accepted: bool,
    pub auto_merged: bool,
    pub conflict_kind: ConflictKind,
    pub reason: String,
    pub resolved_ops: Vec<SyncOp>,
    pub conflicts: Vec<FieldConflict>,
}

fn clip_preview(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

fn format_snapshot_preview(d: &DialogueSnapshot, mask: FieldMask) -> String {
    if mask.intersects(FieldMask::TEXT) {
        return clip_preview(&d.text, 80);
    }
    if mask.intersects(FieldMask::START | FieldMask::END) {
        return format!("{}ms-{}ms", d.start_ms, d.end_ms);
    }
    if mask.intersects(FieldMask::STYLE) {
        return d.style.clone();
    }
    if mask.intersects(FieldMask::LAYER) {
        return format!("Layer {}", d.layer);
    }
    if mask.intersects(FieldMask::ACTOR) {
        return d.actor.clone();
    }
    clip_preview(&d.text, 80)
}

/// Validates a proposed batch of operations against role permissions, room policy, and mandatory line locks.
pub fn validate_ops_against_policy_and_locks(
    member: &PeerIdentity,
    policy: &RoomPolicy,
    line_locks: &HashMap<u64, u32>,
    ops: &[SyncOp],
) -> Result<(), String> {
    let line_count = ops.len();
    for op in ops {
        match op {
            SyncOp::LinePatch {
                uid, field_mask, ..
            } => {
                if field_mask.intersects(FieldMask::TEXT) {
                    let r = check_op_allowed(
                        member.role,
                        member.perm_mask,
                        OpKind::EditText,
                        line_count,
                        policy,
                    );
                    if !r.allowed {
                        return Err(r.reason);
                    }
                }
                if field_mask.intersects(FieldMask::START | FieldMask::END) {
                    let r = check_op_allowed(
                        member.role,
                        member.perm_mask,
                        OpKind::EditTime,
                        line_count,
                        policy,
                    );
                    if !r.allowed {
                        return Err(r.reason);
                    }
                }
                let meta_mask = FieldMask::COMMENT
                    | FieldMask::LAYER
                    | FieldMask::MARGIN
                    | FieldMask::STYLE
                    | FieldMask::ACTOR
                    | FieldMask::EFFECT
                    | FieldMask::EXTRADATA;
                if field_mask.intersects(meta_mask) {
                    let r = check_op_allowed(
                        member.role,
                        member.perm_mask,
                        OpKind::EditMeta,
                        line_count,
                        policy,
                    );
                    if !r.allowed {
                        return Err(r.reason);
                    }
                }
                if let Some(&owner) = line_locks.get(uid) {
                    if !can_modify_locked_line(member.peer_id, member.role, member.perm_mask, owner)
                    {
                        return Err("Line is locked by another collaborator".to_string());
                    }
                }
            }
            SyncOp::LineInsert { .. } => {
                let r = check_op_allowed(
                    member.role,
                    member.perm_mask,
                    OpKind::AddDelLines,
                    line_count,
                    policy,
                );
                if !r.allowed {
                    return Err(r.reason);
                }
            }
            SyncOp::LineDelete { uid } => {
                let r = check_op_allowed(
                    member.role,
                    member.perm_mask,
                    OpKind::AddDelLines,
                    line_count,
                    policy,
                );
                if !r.allowed {
                    return Err(r.reason);
                }
                if let Some(&owner) = line_locks.get(uid) {
                    if !can_modify_locked_line(member.peer_id, member.role, member.perm_mask, owner)
                    {
                        return Err("Cannot delete a line locked by another collaborator".to_string());
                    }
                }
            }
            SyncOp::LineOrder { .. } => {
                let r = check_op_allowed(
                    member.role,
                    member.perm_mask,
                    OpKind::ReorderLines,
                    line_count,
                    policy,
                );
                if !r.allowed {
                    return Err(r.reason);
                }
            }
            SyncOp::StylesReplace { .. } => {
                let r = check_op_allowed(
                    member.role,
                    member.perm_mask,
                    OpKind::EditStyles,
                    line_count,
                    policy,
                );
                if !r.allowed {
                    return Err(r.reason);
                }
            }
            SyncOp::InfoReplace { .. } => {
                let r = check_op_allowed(
                    member.role,
                    member.perm_mask,
                    OpKind::EditScriptInfo,
                    line_count,
                    policy,
                );
                if !r.allowed {
                    return Err(r.reason);
                }
            }
            SyncOp::ExtradataReplace { .. } => {
                let r = check_op_allowed(
                    member.role,
                    member.perm_mask,
                    OpKind::EditMeta,
                    line_count,
                    policy,
                );
                if !r.allowed {
                    return Err(r.reason);
                }
            }
        }
    }
    Ok(())
}

/// Preserve the original insertion permission check and additionally enforce
/// field permissions and line ownership for updates to existing UIDs.
fn checked_proposal<'a>(
    shadow: &DocumentShadow,
    member: &PeerIdentity,
    policy: &RoomPolicy,
    locks: &HashMap<u64, u32>,
    ops: &'a [SyncOp],
) -> Result<std::borrow::Cow<'a, [SyncOp]>, String> {
    validate_ops_against_policy_and_locks(member, policy, locks, ops)?;
    let normalized = crate::state::normalize_reinserts(shadow, ops);
    if matches!(&normalized, std::borrow::Cow::Owned(_)) {
        validate_ops_against_policy_and_locks(member, policy, locks, &normalized)?;
    }
    Ok(normalized)
}

/// Evaluates a peer's proposed operations with full field-level 3-way merge & conflict detection.
#[allow(clippy::too_many_arguments)]
pub fn resolve_proposal_with_3way_merge(
    current_shadow: &DocumentShadow,
    current_rev: u64,
    rev_history: &VecDeque<RevisionRecord>,
    proposer: &PeerIdentity,
    policy: &RoomPolicy,
    line_locks: &HashMap<u64, u32>,
    base_rev: u64,
    proposed_ops: &[SyncOp],
) -> MergeOutcome {
    let mut res = MergeOutcome::default();
    if proposed_ops.is_empty() {
        res.accepted = true;
        return res;
    }

    // Step 1: Mandatory permission & line-lock enforcement
    let normalized = match checked_proposal(current_shadow, proposer, policy, line_locks, proposed_ops) {
        Ok(ops) => ops,
        Err(reason) => {
            res.conflict_kind = ConflictKind::PermissionOrLockDenied;
            res.reason = reason;
            return res;
        }
    };
    let proposed_ops = normalized.as_ref();

    // Step 2: Fast-path when client is up-to-date (or legacy client with base_rev == 0)
    if base_rev == 0 || base_rev >= current_rev {
        res.accepted = true;
        res.resolved_ops = proposed_ops.to_vec();
        return res;
    }

    // Step 3: Check whether revision history still covers (base_rev, current_rev]
    let history_covers = rev_history
        .front()
        .is_some_and(|first| first.rev <= base_rev.saturating_add(1));
    if !history_covers {
        res.accepted = false;
        res.conflict_kind = ConflictKind::StaleBaseRev;
        res.reason = format!(
            "Your local revision ({}) is too far behind host revision ({}); resyncing latest document.",
            base_rev, current_rev
        );
        return res;
    }

    #[derive(Default)]
    struct LineIntervening {
        touched_fields: FieldMask,
        deleted: bool,
        last_author: u32,
        last_rev: u64,
    }

    let mut by_line: HashMap<u64, LineIntervening> = HashMap::new();
    let mut other_reordered = false;
    let mut other_styles = false;
    let mut other_info = false;
    let mut other_extradata = false;
    let mut other_table_author: u32 = 0;
    let mut other_table_rev: u64 = 0;
    let mut any_other_commit = false;

    for rec in rev_history {
        if rec.rev <= base_rev || rec.author_peer_id == proposer.peer_id {
            continue;
        }
        any_other_commit = true;
        for iop in &rec.ops {
            match iop {
                SyncOp::LinePatch {
                    uid, field_mask, ..
                } => {
                    let st = by_line.entry(*uid).or_default();
                    st.touched_fields |= *field_mask;
                    st.last_author = rec.author_peer_id;
                    st.last_rev = rec.rev;
                }
                SyncOp::LineDelete { uid } => {
                    let st = by_line.entry(*uid).or_default();
                    st.deleted = true;
                    st.last_author = rec.author_peer_id;
                    st.last_rev = rec.rev;
                }
                SyncOp::LineOrder { .. } => {
                    other_reordered = true;
                    other_table_author = rec.author_peer_id;
                    other_table_rev = rec.rev;
                }
                SyncOp::StylesReplace { .. } => {
                    other_styles = true;
                    other_table_author = rec.author_peer_id;
                    other_table_rev = rec.rev;
                }
                SyncOp::InfoReplace { .. } => {
                    other_info = true;
                    other_table_author = rec.author_peer_id;
                    other_table_rev = rec.rev;
                }
                SyncOp::ExtradataReplace { .. } => {
                    other_extradata = true;
                    other_table_author = rec.author_peer_id;
                    other_table_rev = rec.rev;
                }
                SyncOp::LineInsert { .. } => {}
            }
        }
    }

    if !any_other_commit {
        res.accepted = true;
        res.resolved_ops = proposed_ops.to_vec();
        return res;
    }

    // Step 4: Field-level 3-way merge & conflict detection
    let mut merged_ops = Vec::with_capacity(proposed_ops.len());
    let mut did_merge = false;

    for op in proposed_ops {
        match op {
            SyncOp::LinePatch {
                uid,
                field_mask,
                line,
            } => {
                let Some(cur_line) = current_shadow.lines.get(uid) else {
                    res.conflict_kind = ConflictKind::DeletedRemotely;
                    let inv = by_line.get(uid);
                    let fc = FieldConflict {
                        uid: *uid,
                        conflicting_fields: *field_mask,
                        other_author_id: inv.map_or(0, |i| i.last_author),
                        other_rev: inv.map_or(0, |i| i.last_rev),
                        local_preview: format_snapshot_preview(line, *field_mask),
                        remote_preview: "(deleted)".to_string(),
                    };
                    res.conflicts.push(fc);
                    res.reason =
                        "Conflict: line was deleted by another collaborator before your edit arrived."
                            .to_string();
                    return res;
                };

                if let Some(inv) = by_line.get(uid) {
                    let overlap = field_mask.intersection(inv.touched_fields);
                    if overlap.is_empty() {
                        did_merge = true;
                        merged_ops.push(op.clone());
                    } else if fields_equal_on_mask(cur_line, line, overlap) {
                        let remaining = field_mask.difference(overlap);
                        did_merge = true;
                        if !remaining.is_empty() {
                            merged_ops.push(SyncOp::LinePatch {
                                uid: *uid,
                                field_mask: remaining,
                                line: line.clone(),
                            });
                        }
                    } else {
                        res.conflict_kind = ConflictKind::SameFieldConcurrentEdit;
                        let fc = FieldConflict {
                            uid: *uid,
                            conflicting_fields: overlap,
                            other_author_id: inv.last_author,
                            other_rev: inv.last_rev,
                            local_preview: format_snapshot_preview(line, overlap),
                            remote_preview: format_snapshot_preview(cur_line, overlap),
                        };
                        res.reason = format!(
                            "Edit conflict on {} (rev #{} by Peer #{}): remote=\"{}\" vs yours=\"{}\"",
                            describe_field_mask(overlap),
                            fc.other_rev,
                            fc.other_author_id,
                            fc.remote_preview,
                            fc.local_preview
                        );
                        res.conflicts.push(fc);
                        return res;
                    }
                } else {
                    merged_ops.push(op.clone());
                }
            }
            SyncOp::LineDelete { uid } => {
                if let Some(inv) = by_line.get(uid) {
                    if !inv.touched_fields.is_empty() && !inv.deleted {
                        res.conflict_kind = ConflictKind::ModifiedRemotelyBeforeDelete;
                        let remote_preview = current_shadow
                            .lines
                            .get(uid)
                            .map(|cur| format_snapshot_preview(cur, inv.touched_fields))
                            .unwrap_or_default();
                        let fc = FieldConflict {
                            uid: *uid,
                            conflicting_fields: inv.touched_fields,
                            other_author_id: inv.last_author,
                            other_rev: inv.last_rev,
                            local_preview: "(delete)".to_string(),
                            remote_preview,
                        };
                        res.reason = format!(
                            "Delete conflict: line was just modified by Peer #{} ({}).",
                            fc.other_author_id,
                            describe_field_mask(fc.conflicting_fields)
                        );
                        res.conflicts.push(fc);
                        return res;
                    }
                }
                if current_shadow.lines.contains_key(uid) {
                    merged_ops.push(op.clone());
                } else {
                    did_merge = true;
                }
            }
            SyncOp::LineInsert {
                uid,
                after_uid,
                line,
            } => {
                let mut adj_after = *after_uid;
                if adj_after != 0 && !current_shadow.lines.contains_key(&adj_after) {
                    adj_after = current_shadow.line_order.last().copied().unwrap_or(0);
                }
                merged_ops.push(SyncOp::LineInsert {
                    uid: *uid,
                    after_uid: adj_after,
                    line: line.clone(),
                });
                did_merge = true;
            }
            SyncOp::LineOrder { .. } => {
                if other_reordered {
                    res.conflict_kind = ConflictKind::ConcurrentTableEdit;
                    res.reason = format!(
                        "Conflict: line order was concurrently modified by Peer #{} at rev #{}.",
                        other_table_author, other_table_rev
                    );
                    return res;
                }
                merged_ops.push(op.clone());
            }
            SyncOp::StylesReplace { .. } => {
                if other_styles {
                    res.conflict_kind = ConflictKind::ConcurrentTableEdit;
                    res.reason = format!(
                        "Conflict: styles were concurrently modified by Peer #{} at rev #{}.",
                        other_table_author, other_table_rev
                    );
                    return res;
                }
                merged_ops.push(op.clone());
            }
            SyncOp::InfoReplace { .. } => {
                if other_info {
                    res.conflict_kind = ConflictKind::ConcurrentTableEdit;
                    res.reason = format!(
                        "Conflict: script info was concurrently modified by Peer #{} at rev #{}.",
                        other_table_author, other_table_rev
                    );
                    return res;
                }
                merged_ops.push(op.clone());
            }
            SyncOp::ExtradataReplace { .. } => {
                if other_extradata {
                    res.conflict_kind = ConflictKind::ConcurrentTableEdit;
                    res.reason = format!(
                        "Conflict: extradata was concurrently modified by Peer #{} at rev #{}.",
                        other_table_author, other_table_rev
                    );
                    return res;
                }
                merged_ops.push(op.clone());
            }
        }
    }

    res.accepted = true;
    res.auto_merged = did_merge;
    res.resolved_ops = merged_ops;
    res
}

/// Authoritative collaboration state machine holding shadow state, 500-revision history,
/// room policy, and mandatory line locks.
#[derive(Debug, Clone)]
pub struct CollabEngine {
    pub shadow: DocumentShadow,
    pub rev: u64,
    pub policy: RoomPolicy,
    pub rev_history: VecDeque<RevisionRecord>,
    pub line_locks: HashMap<u64, u32>,
    max_history: usize,
}

impl Default for CollabEngine {
    fn default() -> Self {
        Self::new(DocumentShadow::default(), RoomPolicy::default())
    }
}

impl CollabEngine {
    pub fn new(shadow: DocumentShadow, policy: RoomPolicy) -> Self {
        Self {
            shadow,
            rev: 1,
            policy,
            rev_history: VecDeque::new(),
            line_locks: HashMap::new(),
            max_history: MAX_REVISION_HISTORY,
        }
    }

    /// Validates operations against current room policy and line locks without mutating state.
    pub fn validate_ops_against_policy_and_locks(
        &self,
        member: &PeerIdentity,
        ops: &[SyncOp],
    ) -> Result<(), String> {
        checked_proposal(&self.shadow, member, &self.policy, &self.line_locks, ops).map(|_| ())
    }

    /// Resolves a proposal without mutating the engine state.
    pub fn resolve_proposal_with_3way_merge(
        &self,
        proposer: &PeerIdentity,
        base_rev: u64,
        proposed_ops: &[SyncOp],
    ) -> MergeOutcome {
        resolve_proposal_with_3way_merge(
            &self.shadow,
            self.rev,
            &self.rev_history,
            proposer,
            &self.policy,
            &self.line_locks,
            base_rev,
            proposed_ops,
        )
    }

    /// Evaluates a proposal and, if accepted, applies `resolved_ops`, increments `rev`,
    /// and appends to the 500-revision history ring buffer.
    pub fn submit_proposal(
        &mut self,
        proposer: &PeerIdentity,
        base_rev: u64,
        proposed_ops: &[SyncOp],
    ) -> MergeOutcome {
        let outcome = self.resolve_proposal_with_3way_merge(proposer, base_rev, proposed_ops);
        if outcome.accepted {
            if !outcome.resolved_ops.is_empty() {
                apply_ops(&mut self.shadow, &outcome.resolved_ops);
            }
            self.rev += 1;
            self.push_revision(self.rev, proposer.peer_id, outcome.resolved_ops.clone());
        }
        outcome
    }

    /// Authoritatively commits local host ops, returning the new revision number.
    pub fn commit_host_ops(&mut self, author_peer_id: u32, ops: Vec<SyncOp>) -> u64 {
        if !ops.is_empty() {
            apply_ops(&mut self.shadow, &ops);
        }
        self.rev += 1;
        self.push_revision(self.rev, author_peer_id, ops);
        self.rev
    }

    /// Records a revision entry while enforcing the 500-revision cap.
    pub fn push_revision(&mut self, rev: u64, author_peer_id: u32, ops: Vec<SyncOp>) {
        self.rev_history.push_back(RevisionRecord {
            rev,
            author_peer_id,
            ops,
        });
        while self.rev_history.len() > self.max_history {
            self.rev_history.pop_front();
        }
    }

    /// Replaces the document shadow (e.g. full snapshot / file switch) and clears revision history.
    pub fn reset_document(&mut self, shadow: DocumentShadow, new_rev: u64) {
        self.shadow = shadow;
        self.rev = new_rev;
        self.rev_history.clear();
    }

    /// Locks a line for `actor` if unlocked or overrideable by `actor`.
    pub fn lock_line(&mut self, uid: u64, actor: &PeerIdentity) -> bool {
        if uid == 0 {
            return false;
        }
        if let Some(&owner) = self.line_locks.get(&uid) {
            if !can_modify_locked_line(actor.peer_id, actor.role, actor.perm_mask, owner) {
                return false;
            }
        }
        self.line_locks.insert(uid, actor.peer_id);
        true
    }

    /// Unlocks a line if `actor` owns the lock or has admin/override privileges.
    pub fn unlock_line(&mut self, uid: u64, actor: &PeerIdentity) -> bool {
        let Some(&owner) = self.line_locks.get(&uid) else {
            return false;
        };
        if can_modify_locked_line(actor.peer_id, actor.role, actor.perm_mask, owner) {
            self.line_locks.remove(&uid);
            true
        } else {
            false
        }
    }

    /// Releases all line locks currently owned by `peer_id`.
    pub fn release_locks_for_peer(&mut self, peer_id: u32) {
        self.line_locks.retain(|_, &mut owner| owner != peer_id);
    }

    /// Returns the deterministic SHA-256 hex digest of the current document shadow.
    pub fn document_hash(&self) -> String {
        compute_document_hash(&self.shadow)
    }
}

/// Entry stored in [`CollabUndoStack`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollabUndoEntry {
    pub description: String,
    pub inverse_ops: Vec<SyncOp>,
    pub forward_ops: Vec<SyncOp>,
}

/// Per-user inverse-operation Undo/Redo stack (default depth 100, min depth 2).
/// Reverting only submits the local user's inverse operations without clobbering teammates' edits.
#[derive(Debug, Clone)]
pub struct CollabUndoStack {
    undo_stack: VecDeque<CollabUndoEntry>,
    redo_stack: VecDeque<CollabUndoEntry>,
    max_depth: usize,
}

impl Default for CollabUndoStack {
    fn default() -> Self {
        Self::new()
    }
}

impl CollabUndoStack {
    pub fn new() -> Self {
        Self {
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            max_depth: DEFAULT_UNDO_MAX_DEPTH,
        }
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub fn max_depth(&self) -> usize {
        self.max_depth
    }

    pub fn set_max_depth(&mut self, depth: usize) {
        self.max_depth = depth.max(MIN_UNDO_MAX_DEPTH);
        while self.undo_stack.len() > self.max_depth {
            self.undo_stack.pop_front();
        }
    }

    pub fn push(
        &mut self,
        description: impl Into<String>,
        inverse_ops: Vec<SyncOp>,
        forward_ops: Vec<SyncOp>,
    ) {
        if forward_ops.is_empty() {
            return;
        }
        self.redo_stack.clear();
        self.undo_stack.push_back(CollabUndoEntry {
            description: description.into(),
            inverse_ops,
            forward_ops,
        });
        while self.undo_stack.len() > self.max_depth {
            self.undo_stack.pop_front();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn undo_description(&self) -> Option<&str> {
        self.undo_stack.back().map(|e| e.description.as_str())
    }

    pub fn redo_description(&self) -> Option<&str> {
        self.redo_stack.back().map(|e| e.description.as_str())
    }

    pub fn pop_undo(&mut self) -> Option<CollabUndoEntry> {
        let entry = self.undo_stack.pop_back()?;
        self.redo_stack.push_back(entry.clone());
        Some(entry)
    }

    pub fn pop_redo(&mut self) -> Option<CollabUndoEntry> {
        let entry = self.redo_stack.pop_back()?;
        self.undo_stack.push_back(entry.clone());
        Some(entry)
    }
}

/// Output of [`HostFailoverMachine::tick`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElectionAction {
    pub should_claim_host: bool,
    pub expected_epoch: u64,
    pub proposed_epoch: u64,
    pub candidate_rank: i32,
}

impl Default for ElectionAction {
    fn default() -> Self {
        Self {
            should_claim_host: false,
            expected_epoch: 0,
            proposed_epoch: 0,
            candidate_rank: -1,
        }
    }
}

fn role_failover_priority(r: Role) -> i32 {
    match r {
        Role::Host => 4,
        Role::CoHost => 3,
        Role::Editor | Role::Translator | Role::Timer | Role::Typesetter => 2,
        Role::Viewer => 1,
    }
}

/// Deterministic failover & epoch-fencing state machine preventing split-brain during host outages.
#[derive(Debug, Clone)]
pub struct HostFailoverMachine {
    host_epoch: u64,
    host_peer_id: u32,
    host_offline: bool,
    host_disconnected_at_ms: i64,
    grace_window_ms: i64,
    last_claim_sent_ms: i64,
    claim_attempts: u32,
}

impl Default for HostFailoverMachine {
    fn default() -> Self {
        Self {
            host_epoch: 1,
            host_peer_id: 0,
            host_offline: false,
            host_disconnected_at_ms: 0,
            grace_window_ms: 30_000,
            last_claim_sent_ms: 0,
            claim_attempts: 0,
        }
    }
}

impl HostFailoverMachine {
    pub fn new(host_peer_id: u32, initial_epoch: u64) -> Self {
        let mut fm = Self::default();
        fm.reset(host_peer_id, initial_epoch);
        fm
    }

    pub fn reset(&mut self, host_peer_id: u32, initial_epoch: u64) {
        self.host_peer_id = host_peer_id;
        self.host_epoch = if initial_epoch == 0 { 1 } else { initial_epoch };
        self.host_offline = false;
        self.host_disconnected_at_ms = 0;
        self.grace_window_ms = 30_000;
        self.last_claim_sent_ms = 0;
        self.claim_attempts = 0;
    }

    pub fn epoch(&self) -> u64 {
        self.host_epoch
    }

    pub fn host_peer_id(&self) -> u32 {
        self.host_peer_id
    }

    pub fn is_host_offline(&self) -> bool {
        self.host_offline
    }

    pub fn grace_deadline_ms(&self) -> i64 {
        self.host_disconnected_at_ms + self.grace_window_ms
    }

    pub fn claim_attempts(&self) -> u32 {
        self.claim_attempts
    }

    /// Checks whether an incoming authoritative host message is valid for the current epoch & host.
    /// Rejects stale-epoch messages from a partitioned old host (split-brain fencing).
    pub fn accept_authority_message(&self, msg_epoch: u64, sender_peer_id: u32) -> bool {
        if msg_epoch != 0 && msg_epoch < self.host_epoch {
            return false;
        }
        if msg_epoch == self.host_epoch
            && sender_peer_id != 0
            && self.host_peer_id != 0
            && sender_peer_id != self.host_peer_id
        {
            return false;
        }
        true
    }

    /// Records host disconnect and starts the local grace countdown.
    pub fn on_host_disconnected(&mut self, now_ms: i64, grace_sec: i32) {
        self.host_offline = true;
        self.host_disconnected_at_ms = now_ms;
        self.grace_window_ms = i64::from(grace_sec.max(1)) * 1000;
        self.last_claim_sent_ms = 0;
        self.claim_attempts = 0;
    }

    /// Records host reconnection; returns `false` if the reconnect carries a stale epoch.
    pub fn on_host_reconnected(&mut self, host_peer_id: u32, msg_epoch: u64) -> bool {
        if msg_epoch != 0 && msg_epoch < self.host_epoch {
            return false;
        }
        if msg_epoch > self.host_epoch {
            self.host_epoch = msg_epoch;
        }
        if host_peer_id != 0 {
            self.host_peer_id = host_peer_id;
        }
        self.host_offline = false;
        self.last_claim_sent_ms = 0;
        self.claim_attempts = 0;
        true
    }

    /// Records authoritative host transfer / failover result; returns `false` if `msg_epoch` is stale.
    pub fn on_host_changed(&mut self, new_host_peer_id: u32, msg_epoch: u64) -> bool {
        if new_host_peer_id == 0 {
            return false;
        }
        if msg_epoch != 0 && msg_epoch < self.host_epoch {
            return false;
        }
        if msg_epoch > self.host_epoch {
            self.host_epoch = msg_epoch;
        } else {
            self.host_epoch += 1;
        }
        self.host_peer_id = new_host_peer_id;
        self.host_offline = false;
        self.last_claim_sent_ms = 0;
        self.claim_attempts = 0;
        true
    }

    /// Increments epoch when this node locally initiates a manual host transfer or new session.
    pub fn bump_epoch(&mut self) -> u64 {
        self.host_epoch += 1;
        self.host_epoch
    }

    /// Deterministic failover ranking: CoHost > active editing roles > Viewer,
    /// tie-broken by lowest `peer_id`. Excludes `dead_host_id`, existing hosts, and `pending_approval` peers.
    pub fn rank_failover_candidates(members: &[PeerIdentity], dead_host_id: u32) -> Vec<u32> {
        let mut eligible: Vec<&PeerIdentity> = members
            .iter()
            .filter(|m| {
                m.peer_id != 0 && m.peer_id != dead_host_id && !m.is_host && !m.pending_approval
            })
            .collect();
        eligible.sort_by(|a, b| {
            let pa = role_failover_priority(a.role);
            let pb = role_failover_priority(b.role);
            pb.cmp(&pa).then_with(|| a.peer_id.cmp(&b.peer_id))
        });
        eligible.into_iter().map(|m| m.peer_id).collect()
    }

    /// Periodic tick on non-host peers while host is offline.
    /// Rank 0 claims immediately upon grace timeout; rank `k` escalates after `k * retry_interval_ms`
    /// if higher-ranked candidates are unresponsive, with a cap of 5 claim attempts.
    pub fn tick(
        &mut self,
        now_ms: i64,
        self_peer_id: u32,
        members: &[PeerIdentity],
        relay_signaled_timeout: bool,
        retry_interval_ms: i64,
    ) -> ElectionAction {
        let mut action = ElectionAction::default();
        if self_peer_id == 0 || self_peer_id == self.host_peer_id {
            return action;
        }

        if relay_signaled_timeout && !self.host_offline {
            self.host_offline = true;
            self.host_disconnected_at_ms = now_ms - self.grace_window_ms;
        }
        if !self.host_offline {
            return action;
        }

        let deadline = self.host_disconnected_at_ms + self.grace_window_ms;
        if !relay_signaled_timeout && now_ms < deadline {
            return action;
        }

        let ranked = Self::rank_failover_candidates(members, self.host_peer_id);
        let Some(rank_usize) = ranked.iter().position(|&id| id == self_peer_id) else {
            return action;
        };
        let rank = rank_usize as i32;

        let retry_ms = retry_interval_ms.max(500);
        let my_turn_ms = deadline + i64::from(rank) * retry_ms;
        if !relay_signaled_timeout && now_ms < my_turn_ms {
            return action;
        }
        if relay_signaled_timeout && rank > 0 && now_ms < my_turn_ms {
            return action;
        }

        if self.claim_attempts >= MAX_FAILOVER_CLAIM_ATTEMPTS {
            return action;
        }
        if self.last_claim_sent_ms != 0 && (now_ms - self.last_claim_sent_ms) < retry_ms {
            return action;
        }

        self.last_claim_sent_ms = now_ms;
        self.claim_attempts += 1;
        action.should_claim_host = true;
        action.expected_epoch = self.host_epoch;
        action.proposed_epoch = self.host_epoch + 1;
        action.candidate_rank = rank;
        action
    }

    /// Computes automatic reconnect backoff delay in milliseconds matching upstream `ScheduleReconnect`:
    /// `attempt` is 1-indexed (`1..=15`), returning `Some(min(5000, 1000 * attempt))`, or `None` once exhausted.
    pub fn reconnect_backoff_ms(attempt: u32) -> Option<u64> {
        if attempt == 0 || attempt > MAX_RECONNECT_ATTEMPTS {
            return None;
        }
        Some(5000u64.min(u64::from(attempt) * 1000))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::PERM_ALL;
    use crate::state::compute_inverse_ops;

    fn make_test_engine() -> CollabEngine {
        let mut shadow = DocumentShadow::default();
        let d1 = DialogueSnapshot {
            uid: 101,
            start_ms: 1000,
            end_ms: 4000,
            style: "Default".to_string(),
            text: "Hello world".to_string(),
            ..Default::default()
        };
        let d2 = DialogueSnapshot {
            uid: 102,
            start_ms: 4500,
            end_ms: 8000,
            style: "Default".to_string(),
            text: "Second line".to_string(),
            ..Default::default()
        };
        shadow.line_order = vec![101, 102];
        shadow.lines.insert(101, d1);
        shadow.lines.insert(102, d2);
        shadow.styles_raw = vec![
            "Style: Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1"
                .to_string(),
        ];
        shadow
            .info
            .push(("Title".to_string(), "Test Project".to_string()));
        CollabEngine::new(shadow, RoomPolicy::default())
    }

    fn make_peer(id: u32, role: Role, is_host: bool, pending: bool) -> PeerIdentity {
        PeerIdentity {
            peer_id: id,
            role,
            perm_mask: if is_host {
                PERM_ALL
            } else {
                role.default_perm_mask()
            },
            is_host,
            pending_approval: pending,
        }
    }

    fn make_patch(uid: u64, mask: FieldMask, snap: DialogueSnapshot) -> SyncOp {
        SyncOp::LinePatch {
            uid,
            field_mask: mask,
            line: snap,
        }
    }

    #[test]
    fn existing_uid_insert_is_a_full_update_without_reordering_or_bypassing_locks() {
        let mut host = make_test_engine();
        let original = host.shadow.clone();
        let editor = make_peer(2, Role::Editor, false, false);
        let timer = make_peer(3, Role::Timer, false, false);
        let line = DialogueSnapshot {
            uid: 101,
            actor: "Updated".into(),
            margin: [7, 8, 9],
            text: "修改".into(),
            ..Default::default()
        };
        let ops = [SyncOp::LineInsert { uid: 101, after_uid: 102, line: line.clone() }];
        assert!(!host.submit_proposal(&timer, 1, &ops).accepted);
        host.line_locks.insert(101, timer.peer_id);
        assert!(!host.submit_proposal(&editor, 1, &ops).accepted);
        assert_eq!(host.shadow, original);
        host.line_locks.clear();
        assert!(host.submit_proposal(&editor, 1, &ops).accepted);
        assert_eq!(host.shadow.lines[&101], line);
        assert_eq!(host.shadow.line_order, original.line_order);

        let inverse = crate::state::compute_inverse_ops(&original, &ops);
        apply_ops(&mut host.shadow, &inverse);
        assert_eq!(host.shadow, original);
        let move_ops = [SyncOp::LineDelete { uid: 101 }, ops[0].clone()];
        assert!(host.submit_proposal(&editor, 2, &move_ops).accepted);
        assert_eq!(host.shadow.line_order, vec![102, 101]);
        apply_ops(&mut host.shadow, &crate::state::compute_inverse_ops(&original, &move_ops));
        assert_eq!(host.shadow, original);
    }

    #[test]
    fn disjoint_field_concurrent_edit_auto_merges_losslessly() {
        let mut host = make_test_engine();
        let initial_shadow = host.shadow.clone();
        let timer_peer = make_peer(2, Role::Timer, false, false);
        let trans_peer = make_peer(3, Role::Translator, false, false);

        let mut time_snap = host.shadow.lines[&101].clone();
        time_snap.start_ms = 1250;
        time_snap.end_ms = 4350;
        let op_time = make_patch(101, FieldMask::START | FieldMask::END, time_snap);

        let mut text_snap = host.shadow.lines[&101].clone();
        text_snap.text = "你好，世界".to_string();
        let op_text = make_patch(101, FieldMask::TEXT, text_snap);

        let r1 = host.submit_proposal(&timer_peer, 1, &[op_time]);
        assert!(r1.accepted);
        assert_eq!(host.rev, 2);

        // Stale base_rev=1 touching disjoint FIELD_TEXT -> auto-merges losslessly!
        let r2 = host.submit_proposal(&trans_peer, 1, &[op_text]);
        assert!(r2.accepted);
        assert!(r2.auto_merged);
        assert_eq!(r2.conflict_kind, ConflictKind::None);
        assert_eq!(host.rev, 3);

        let merged = &host.shadow.lines[&101];
        assert_eq!(merged.start_ms, 1250);
        assert_eq!(merged.end_ms, 4350);
        assert_eq!(merged.text, "你好，世界");

        // Replica replaying rev 2 & rev 3 converges to bit-identical document hash
        let mut replica = initial_shadow;
        apply_ops(&mut replica, &r1.resolved_ops);
        apply_ops(&mut replica, &r2.resolved_ops);
        assert_eq!(compute_document_hash(&replica), host.document_hash());
    }

    #[test]
    fn same_field_concurrent_edit_detects_conflict_without_silent_overwrite() {
        let mut host = make_test_engine();
        let alice = make_peer(2, Role::Editor, false, false);
        let bob = make_peer(3, Role::Editor, false, false);

        let mut alice_snap = host.shadow.lines[&101].clone();
        alice_snap.text = "Alice's polished translation".to_string();

        let mut bob_snap = host.shadow.lines[&101].clone();
        bob_snap.text = "Bob's competing translation".to_string();

        let r_alice = host.submit_proposal(&alice, 1, &[make_patch(101, FieldMask::TEXT, alice_snap)]);
        assert!(r_alice.accepted);
        assert_eq!(host.rev, 2);

        let r_bob = host.submit_proposal(&bob, 1, &[make_patch(101, FieldMask::TEXT, bob_snap)]);
        assert!(!r_bob.accepted);
        assert_eq!(r_bob.conflict_kind, ConflictKind::SameFieldConcurrentEdit);
        assert_eq!(r_bob.conflicts.len(), 1);
        assert_eq!(r_bob.conflicts[0].uid, 101);
        assert_eq!(r_bob.conflicts[0].conflicting_fields, FieldMask::TEXT);
        assert_eq!(r_bob.conflicts[0].other_author_id, 2);
        assert_eq!(r_bob.conflicts[0].other_rev, 2);
        assert_eq!(r_bob.conflicts[0].remote_preview, "Alice's polished translation");
        assert_eq!(r_bob.conflicts[0].local_preview, "Bob's competing translation");

        assert_eq!(host.shadow.lines[&101].text, "Alice's polished translation");
        assert_eq!(host.rev, 2);
    }

    #[test]
    fn convergent_identical_same_field_edit_does_not_false_conflict() {
        let mut host = make_test_engine();
        let alice = make_peer(2, Role::Editor, false, false);
        let bob = make_peer(3, Role::Editor, false, false);

        let mut snap = host.shadow.lines[&101].clone();
        snap.text = "Fixed typo".to_string();
        assert!(
            host.submit_proposal(&alice, 1, &[make_patch(101, FieldMask::TEXT, snap.clone())])
                .accepted
        );

        let mut bob_snap = snap;
        bob_snap.style = "Top".to_string();
        let r_bob = host.submit_proposal(
            &bob,
            1,
            &[make_patch(101, FieldMask::TEXT | FieldMask::STYLE, bob_snap)],
        );
        assert!(r_bob.accepted);
        assert!(r_bob.auto_merged);
        // Redundant TEXT bit stripped, only STYLE kept
        assert_eq!(r_bob.resolved_ops.len(), 1);
        if let SyncOp::LinePatch { field_mask, .. } = &r_bob.resolved_ops[0] {
            assert_eq!(*field_mask, FieldMask::STYLE);
        } else {
            panic!("expected narrowed LinePatch");
        }
        assert_eq!(host.shadow.lines[&101].text, "Fixed typo");
        assert_eq!(host.shadow.lines[&101].style, "Top");
    }

    #[test]
    fn delete_vs_modify_and_modify_vs_delete_conflicts_blocked() {
        // Case A: Peer 2 deletes line 101, Peer 3 concurrently modifies line 101
        {
            let mut host = make_test_engine();
            let orig_101 = host.shadow.lines[&101].clone();
            let p2 = make_peer(2, Role::Editor, false, false);
            let p3 = make_peer(3, Role::Editor, false, false);

            assert!(host.submit_proposal(&p2, 1, &[SyncOp::LineDelete { uid: 101 }]).accepted);

            let mut s3 = orig_101;
            s3.text = "Late edit on deleted line".to_string();
            let r3 = host.submit_proposal(&p3, 1, &[make_patch(101, FieldMask::TEXT, s3)]);
            assert!(!r3.accepted);
            assert_eq!(r3.conflict_kind, ConflictKind::DeletedRemotely);
        }

        // Case B: Peer 2 edits line 102, Peer 3 concurrently deletes line 102
        {
            let mut host = make_test_engine();
            let p2 = make_peer(2, Role::Editor, false, false);
            let p3 = make_peer(3, Role::Editor, false, false);

            let mut s2 = host.shadow.lines[&102].clone();
            s2.text = "Important fresh edit".to_string();
            assert!(host.submit_proposal(&p2, 1, &[make_patch(102, FieldMask::TEXT, s2)]).accepted);

            let r3 = host.submit_proposal(&p3, 1, &[SyncOp::LineDelete { uid: 102 }]);
            assert!(!r3.accepted);
            assert_eq!(r3.conflict_kind, ConflictKind::ModifiedRemotelyBeforeDelete);
            assert_eq!(host.shadow.lines[&102].text, "Important fresh edit");
        }
    }

    #[test]
    fn concurrent_line_inserts_commute_and_survive_deleted_anchor() {
        let mut host = make_test_engine();
        let p2 = make_peer(2, Role::Editor, false, false);
        let p3 = make_peer(3, Role::Editor, false, false);

        let ins2 = SyncOp::LineInsert {
            uid: 201,
            after_uid: 101,
            line: DialogueSnapshot {
                uid: 201,
                text: "Inserted by peer 2".to_string(),
                ..Default::default()
            },
        };
        let ins3 = SyncOp::LineInsert {
            uid: 301,
            after_uid: 101,
            line: DialogueSnapshot {
                uid: 301,
                text: "Inserted by peer 3".to_string(),
                ..Default::default()
            },
        };

        assert!(host.submit_proposal(&p2, 1, &[ins2]).accepted);
        let r3 = host.submit_proposal(&p3, 1, &[ins3]);
        assert!(r3.accepted);
        assert!(r3.auto_merged);
        assert_eq!(host.shadow.line_order.len(), 4);
        assert!(host.shadow.lines.contains_key(&201));
        assert!(host.shadow.lines.contains_key(&301));

        // Peer 2 deletes line 102 while Peer 3 concurrently inserts after deleted anchor 102
        let snap_rev = host.rev;
        assert!(host.submit_proposal(&p2, snap_rev, &[SyncOp::LineDelete { uid: 102 }]).accepted);

        let ins_after_deleted = SyncOp::LineInsert {
            uid: 302,
            after_uid: 102,
            line: DialogueSnapshot {
                uid: 302,
                text: "Survived deleted anchor".to_string(),
                ..Default::default()
            },
        };
        let r_surv = host.submit_proposal(&p3, snap_rev, &[ins_after_deleted]);
        assert!(r_surv.accepted);
        assert!(host.shadow.lines.contains_key(&302));
    }

    #[test]
    fn stale_base_rev_beyond_history_window_triggers_resync_reject() {
        let mut host = make_test_engine();
        let p2 = make_peer(2, Role::Editor, false, false);
        let p3 = make_peer(3, Role::Editor, false, false);

        for i in 0..505 {
            let mut s = host.shadow.lines[&102].clone();
            s.text = format!("Commit #{}", i);
            let rev = host.rev;
            assert!(host.submit_proposal(&p2, rev, &[make_patch(102, FieldMask::TEXT, s)]).accepted);
        }
        assert!(host.rev_history.front().unwrap().rev > 2);

        let mut stale = host.shadow.lines[&101].clone();
        stale.text = "Very stale edit".to_string();
        let r3 = host.submit_proposal(&p3, 1, &[make_patch(101, FieldMask::TEXT, stale)]);
        assert!(!r3.accepted);
        assert_eq!(r3.conflict_kind, ConflictKind::StaleBaseRev);
    }

    #[test]
    fn mandatory_line_lock_mutex_and_role_permissions_enforced() {
        let mut host = make_test_engine();
        let host_peer = make_peer(1, Role::Host, true, false);
        let cohost = make_peer(2, Role::CoHost, false, false);
        let editor_owner = make_peer(3, Role::Editor, false, false);
        let editor_other = make_peer(4, Role::Editor, false, false);
        let timer = make_peer(5, Role::Timer, false, false);

        assert!(host.lock_line(101, &editor_owner));

        let mut s = host.shadow.lines[&101].clone();
        s.text = "Attempt by non-owner".to_string();
        let rev = host.rev;
        let r_blocked = host.submit_proposal(&editor_other, rev, &[make_patch(101, FieldMask::TEXT, s.clone())]);
        assert!(!r_blocked.accepted);
        assert_eq!(r_blocked.conflict_kind, ConflictKind::PermissionOrLockDenied);

        assert!(!host.submit_proposal(&editor_other, rev, &[SyncOp::LineDelete { uid: 101 }]).accepted);

        s.text = "Allowed by lock owner".to_string();
        assert!(host.submit_proposal(&editor_owner, host.rev, &[make_patch(101, FieldMask::TEXT, s.clone())]).accepted);

        s.text = "Override by CoHost".to_string();
        assert!(host.submit_proposal(&cohost, host.rev, &[make_patch(101, FieldMask::TEXT, s.clone())]).accepted);

        s.text = "Override by Host".to_string();
        assert!(host.submit_proposal(&host_peer, host.rev, &[make_patch(101, FieldMask::TEXT, s)]).accepted);

        let mut s102 = host.shadow.lines[&102].clone();
        s102.text = "Timer illegal text".to_string();
        assert!(!host.submit_proposal(&timer, host.rev, &[make_patch(102, FieldMask::TEXT, s102)]).accepted);

        let mut s102_time = host.shadow.lines[&102].clone();
        s102_time.start_ms = 5000;
        s102_time.end_ms = 8500;
        assert!(
            host.submit_proposal(&timer, host.rev, &[make_patch(102, FieldMask::START | FieldMask::END, s102_time)])
                .accepted
        );
    }

    #[test]
    fn per_user_local_undo_does_not_clobber_teammate_edits() {
        let mut host = make_test_engine();
        let alice = make_peer(2, Role::Editor, false, false);
        let bob = make_peer(3, Role::Editor, false, false);

        let before_alice = host.shadow.clone();
        let mut a_snap = host.shadow.lines[&101].clone();
        a_snap.text = "Alice edit".to_string();
        let alice_fwd = vec![make_patch(101, FieldMask::TEXT, a_snap)];
        let alice_inv = compute_inverse_ops(&before_alice, &alice_fwd);

        let mut alice_undo = CollabUndoStack::new();
        alice_undo.push("Edit line 101", alice_inv, alice_fwd.clone());
        assert!(host.submit_proposal(&alice, host.rev, &alice_fwd).accepted);

        let mut b_snap = host.shadow.lines[&102].clone();
        b_snap.text = "Bob edit must survive".to_string();
        assert!(host.submit_proposal(&bob, host.rev, &[make_patch(102, FieldMask::TEXT, b_snap)]).accepted);

        let undo_entry = alice_undo.pop_undo().expect("undo entry");
        assert!(host.submit_proposal(&alice, host.rev, &undo_entry.inverse_ops).accepted);
        assert_eq!(host.shadow.lines[&101].text, "Hello world");
        assert_eq!(host.shadow.lines[&102].text, "Bob edit must survive");

        // Redo restores Alice's edit without touching Bob's
        let redo_entry = alice_undo.pop_redo().expect("redo entry");
        assert!(host.submit_proposal(&alice, host.rev, &redo_entry.forward_ops).accepted);
        assert_eq!(host.shadow.lines[&101].text, "Alice edit");
        assert_eq!(host.shadow.lines[&102].text, "Bob edit must survive");
    }

    #[test]
    fn undo_stack_min_depth_and_eviction() {
        let mut stack = CollabUndoStack::new();
        stack.set_max_depth(1); // Clamped to min 2
        assert_eq!(stack.max_depth(), 2);

        for i in 1u64..=4 {
            let op = SyncOp::LineDelete { uid: i };
            stack.push(format!("Op {}", i), vec![op.clone()], vec![op]);
        }
        assert_eq!(stack.undo_len(), 2);
        assert_eq!(stack.undo_description(), Some("Op 4"));
    }

    #[test]
    fn host_failover_ranking_timeout_and_double_failure_escalation() {
        let members = vec![
            make_peer(1, Role::Host, true, false),
            make_peer(2, Role::Viewer, false, false),
            make_peer(3, Role::Editor, false, true), // pending approval -> skipped!
            make_peer(4, Role::Editor, false, false),
            make_peer(5, Role::CoHost, false, false),
            make_peer(6, Role::Translator, false, false),
        ];

        let ranked = HostFailoverMachine::rank_failover_candidates(&members, 1);
        assert_eq!(ranked, vec![5, 4, 6, 2]);

        let mut peer4_fm = HostFailoverMachine::new(1, 1);
        peer4_fm.on_host_disconnected(10_000, 30); // deadline = 40_000ms

        assert!(!peer4_fm.tick(39_000, 4, &members, false, 3000).should_claim_host);
        assert!(!peer4_fm.tick(40_000, 4, &members, false, 3000).should_claim_host);

        let act = peer4_fm.tick(43_000, 4, &members, false, 3000);
        assert!(act.should_claim_host);
        assert_eq!(act.expected_epoch, 1);
        assert_eq!(act.proposed_epoch, 2);
        assert_eq!(act.candidate_rank, 1);

        // Throttled within retry interval, max 5 attempts total
        assert!(!peer4_fm.tick(44_000, 4, &members, false, 3000).should_claim_host);
        for k in 2..=5 {
            assert!(peer4_fm.tick(43_000 + (k - 1) * 3000, 4, &members, false, 3000).should_claim_host);
        }
        assert!(!peer4_fm.tick(70_000, 4, &members, false, 3000).should_claim_host);

        // Reconnect backoff schedule
        assert_eq!(HostFailoverMachine::reconnect_backoff_ms(1), Some(1000));
        assert_eq!(HostFailoverMachine::reconnect_backoff_ms(5), Some(5000));
        assert_eq!(HostFailoverMachine::reconnect_backoff_ms(15), Some(5000));
        assert_eq!(HostFailoverMachine::reconnect_backoff_ms(16), None);
    }

    #[test]
    fn host_epoch_fencing_blocks_split_brain_old_host() {
        let mut peer_fm = HostFailoverMachine::new(1, 1);
        assert!(peer_fm.accept_authority_message(1, 1));
        assert!(!peer_fm.accept_authority_message(1, 4));

        peer_fm.on_host_disconnected(1000, 10);
        assert!(peer_fm.on_host_changed(5, 2));
        assert_eq!(peer_fm.epoch(), 2);
        assert_eq!(peer_fm.host_peer_id(), 5);
        assert!(!peer_fm.is_host_offline());

        // Partitioned old host #1 sends stale epoch=1 -> fenced off!
        assert!(!peer_fm.accept_authority_message(1, 1));
        assert!(!peer_fm.on_host_reconnected(1, 1));
        assert!(!peer_fm.on_host_changed(1, 1));

        // Authoritative new host #5 at epoch 2 accepted
        assert!(peer_fm.accept_authority_message(2, 5));
    }

    #[test]
    fn concurrent_table_edits_on_styles_and_order_detected() {
        let mut host = make_test_engine();
        let p2 = make_peer(2, Role::Editor, false, false);
        let p3 = make_peer(3, Role::Editor, false, false);

        assert!(host
            .submit_proposal(
                &p2,
                1,
                &[SyncOp::StylesReplace {
                    styles_raw: vec!["Style: A".to_string()]
                }]
            )
            .accepted);

        let r3 = host.submit_proposal(
            &p3,
            1,
            &[SyncOp::StylesReplace {
                styles_raw: vec!["Style: B".to_string()]
            }],
        );
        assert!(!r3.accepted);
        assert_eq!(r3.conflict_kind, ConflictKind::ConcurrentTableEdit);
    }
}
