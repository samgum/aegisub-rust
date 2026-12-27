//! Role-based and bitmask permission model for Aegisub real-time collaboration.
//!
//! Matches upstream `samgum/Aegisub` (`libaegisub/collab/permissions.h` & `.cpp`).

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

pub const PERM_NONE: u32 = 0;
pub const PERM_EDIT_TEXT: u32 = 1 << 0;
pub const PERM_EDIT_TIME: u32 = 1 << 1;
pub const PERM_EDIT_META: u32 = 1 << 2;
pub const PERM_ADD_DEL_LINES: u32 = 1 << 3;
pub const PERM_REORDER_LINES: u32 = 1 << 4;
pub const PERM_EDIT_STYLES: u32 = 1 << 5;
pub const PERM_EDIT_SCRIPTINFO: u32 = 1 << 6;
pub const PERM_BULK_OPS: u32 = 1 << 7;
pub const PERM_LOCK_LINES: u32 = 1 << 8;
pub const PERM_MANAGE_MEMBERS: u32 = 1 << 9;
pub const PERM_REPLACE_DOC: u32 = 1 << 10;
pub const PERM_ALL: u32 = 0x7FF;

/// Collaborator role presets with exact wire string names and default permission masks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Host,
    CoHost,
    Editor,
    Timer,
    Translator,
    Typesetter,
    Viewer,
}

impl Default for Role {
    fn default() -> Self {
        Self::Viewer
    }
}

impl Role {
    /// Returns the default 11-bit permission mask for this role.
    pub const fn default_perm_mask(self) -> u32 {
        match self {
            Self::Host => PERM_ALL,
            Self::CoHost => {
                PERM_EDIT_TEXT
                    | PERM_EDIT_TIME
                    | PERM_EDIT_META
                    | PERM_ADD_DEL_LINES
                    | PERM_REORDER_LINES
                    | PERM_EDIT_STYLES
                    | PERM_EDIT_SCRIPTINFO
                    | PERM_BULK_OPS
                    | PERM_LOCK_LINES
                    | PERM_MANAGE_MEMBERS
            }
            Self::Editor => {
                PERM_EDIT_TEXT
                    | PERM_EDIT_TIME
                    | PERM_EDIT_META
                    | PERM_ADD_DEL_LINES
                    | PERM_REORDER_LINES
                    | PERM_EDIT_STYLES
                    | PERM_BULK_OPS
                    | PERM_LOCK_LINES
            }
            Self::Timer => {
                PERM_EDIT_TIME
                    | PERM_EDIT_META
                    | PERM_ADD_DEL_LINES
                    | PERM_REORDER_LINES
                    | PERM_BULK_OPS
                    | PERM_LOCK_LINES
            }
            Self::Translator => PERM_EDIT_TEXT | PERM_EDIT_META | PERM_LOCK_LINES,
            Self::Typesetter => {
                PERM_EDIT_TEXT
                    | PERM_EDIT_TIME
                    | PERM_EDIT_META
                    | PERM_ADD_DEL_LINES
                    | PERM_EDIT_STYLES
                    | PERM_EDIT_SCRIPTINFO
                    | PERM_BULK_OPS
                    | PERM_LOCK_LINES
            }
            Self::Viewer => PERM_NONE,
        }
    }

    /// Canonical lowercase wire representation of this role.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::CoHost => "cohost",
            Self::Editor => "editor",
            Self::Timer => "timer",
            Self::Translator => "translator",
            Self::Typesetter => "typesetter",
            Self::Viewer => "viewer",
        }
    }

    /// Parses a role name (case-insensitive), supporting aliases `"admin" -> CoHost`,
    /// `"proofreader" -> Translator`, and defaulting unknown strings to `Viewer`.
    pub fn parse(s: &str) -> Self {
        parse_role(s)
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Role {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(parse_role(s))
    }
}

/// Free function returning the default permission mask for a [`Role`].
pub const fn default_perm_mask_for_role(role: Role) -> u32 {
    role.default_perm_mask()
}

/// Parses a role string (case-insensitive): `"admin"` -> `CoHost`, `"proofreader"` -> `Translator`,
/// unknown -> `Viewer`.
pub fn parse_role(s: &str) -> Role {
    match s.to_ascii_lowercase().as_str() {
        "host" => Role::Host,
        "cohost" | "admin" => Role::CoHost,
        "editor" => Role::Editor,
        "timer" => Role::Timer,
        "translator" | "proofreader" => Role::Translator,
        "typesetter" => Role::Typesetter,
        _ => Role::Viewer,
    }
}

/// Categories of document mutations checked against room policy and member permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpKind {
    EditText,
    EditTime,
    EditMeta,
    AddDelLines,
    ReorderLines,
    EditStyles,
    EditScriptInfo,
    ReplaceDoc,
}

/// Room-level collaboration security & governance policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomPolicy {
    pub global_frozen: bool,
    pub link_enabled: bool,
    pub approval_required: bool,
    pub default_join_role: Role,
    pub bulk_op_threshold: u32,
}

impl Default for RoomPolicy {
    fn default() -> Self {
        Self {
            global_frozen: false,
            link_enabled: true,
            approval_required: false,
            default_join_role: Role::Editor,
            bulk_op_threshold: 50,
        }
    }
}

/// Outcome of a permission check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionCheckResult {
    pub allowed: bool,
    pub reason: String,
}

impl PermissionCheckResult {
    pub fn allow() -> Self {
        Self {
            allowed: true,
            reason: String::new(),
        }
    }

    pub fn deny(reason: impl Into<String>) -> Self {
        Self {
            allowed: false,
            reason: reason.into(),
        }
    }
}

/// Evaluates whether an operation by a member with `(role, perm_mask)` is allowed under `policy`.
pub fn check_op_allowed(
    role: Role,
    perm_mask: u32,
    kind: OpKind,
    affected_lines: usize,
    policy: &RoomPolicy,
) -> PermissionCheckResult {
    if role == Role::Host {
        return PermissionCheckResult::allow();
    }

    if policy.global_frozen && (perm_mask & PERM_MANAGE_MEMBERS) == 0 {
        return PermissionCheckResult::deny("Room is currently frozen by host");
    }

    let (required, label) = match kind {
        OpKind::EditText => (PERM_EDIT_TEXT, "editing subtitle text"),
        OpKind::EditTime => (PERM_EDIT_TIME, "editing timestamps"),
        OpKind::EditMeta => (PERM_EDIT_META, "editing line metadata"),
        OpKind::AddDelLines => (PERM_ADD_DEL_LINES, "adding or deleting lines"),
        OpKind::ReorderLines => (PERM_REORDER_LINES, "reordering lines"),
        OpKind::EditStyles => (PERM_EDIT_STYLES, "editing styles"),
        OpKind::EditScriptInfo => (PERM_EDIT_SCRIPTINFO, "editing script info"),
        OpKind::ReplaceDoc => (PERM_REPLACE_DOC, "replacing the document"),
    };

    if (perm_mask & required) == 0 {
        return PermissionCheckResult::deny(format!("No permission for {}", label));
    }

    if policy.bulk_op_threshold > 0
        && affected_lines > policy.bulk_op_threshold as usize
        && (perm_mask & PERM_BULK_OPS) == 0
    {
        return PermissionCheckResult::deny(format!(
            "Bulk edit exceeds your line limit ({} lines)",
            policy.bulk_op_threshold
        ));
    }

    PermissionCheckResult::allow()
}

/// Checks whether `actor` may modify a line locked by `lock_owner_peer_id` (`0` = unlocked).
pub fn can_modify_locked_line(
    actor_peer_id: u32,
    actor_role: Role,
    actor_perm_mask: u32,
    lock_owner_peer_id: u32,
) -> bool {
    if lock_owner_peer_id == 0 {
        return true;
    }
    if actor_peer_id == lock_owner_peer_id {
        return true;
    }
    if actor_role == Role::Host || actor_role == Role::CoHost {
        return true;
    }
    (actor_perm_mask & PERM_MANAGE_MEMBERS) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_role_default_masks_and_parsing() {
        assert_eq!(Role::Host.default_perm_mask(), 0x7FF);
        assert_eq!(Role::CoHost.default_perm_mask(), 0x3FF);
        assert_eq!(Role::Editor.default_perm_mask(), 0x1BF);
        assert_eq!(Role::Timer.default_perm_mask(), 0x19E);
        assert_eq!(Role::Translator.default_perm_mask(), 0x105);
        assert_eq!(Role::Typesetter.default_perm_mask(), 0x1EF);
        assert_eq!(Role::Viewer.default_perm_mask(), 0x000);

        assert_eq!(parse_role("HOST"), Role::Host);
        assert_eq!(parse_role("cohost"), Role::CoHost);
        assert_eq!(parse_role("admin"), Role::CoHost);
        assert_eq!(parse_role("Editor"), Role::Editor);
        assert_eq!(parse_role("timer"), Role::Timer);
        assert_eq!(parse_role("translator"), Role::Translator);
        assert_eq!(parse_role("proofreader"), Role::Translator);
        assert_eq!(parse_role("typesetter"), Role::Typesetter);
        assert_eq!(parse_role("unknown_role"), Role::Viewer);
        assert_eq!(Role::CoHost.as_str(), "cohost");
    }

    #[test]
    fn role_presets_and_enforcement() {
        let mut policy = RoomPolicy::default();
        policy.bulk_op_threshold = 50;

        // Timer can edit timestamps but NOT text
        let timer_mask = Role::Timer.default_perm_mask();
        assert!(check_op_allowed(Role::Timer, timer_mask, OpKind::EditTime, 1, &policy).allowed);
        assert!(!check_op_allowed(Role::Timer, timer_mask, OpKind::EditText, 1, &policy).allowed);

        // Translator can edit text, blocked on time & bulk > 50 lines
        let trans_mask = Role::Translator.default_perm_mask();
        assert!(
            check_op_allowed(Role::Translator, trans_mask, OpKind::EditText, 10, &policy).allowed
        );
        assert!(
            !check_op_allowed(Role::Translator, trans_mask, OpKind::EditTime, 1, &policy).allowed
        );
        assert!(
            !check_op_allowed(Role::Translator, trans_mask, OpKind::EditText, 60, &policy).allowed
        );

        // Global freeze blocks Editor, allows Host & Co-Host
        policy.global_frozen = true;
        let editor_mask = Role::Editor.default_perm_mask();
        assert!(!check_op_allowed(Role::Editor, editor_mask, OpKind::EditText, 1, &policy).allowed);
        assert!(check_op_allowed(Role::Host, PERM_ALL, OpKind::EditText, 1, &policy).allowed);
        assert!(check_op_allowed(
            Role::CoHost,
            Role::CoHost.default_perm_mask(),
            OpKind::EditText,
            1,
            &policy
        )
        .allowed);

        // Line lock ownership
        assert!(!can_modify_locked_line(3, Role::Editor, editor_mask, 2));
        assert!(can_modify_locked_line(2, Role::Editor, editor_mask, 2));
        assert!(can_modify_locked_line(1, Role::Host, PERM_ALL, 2));
        assert!(can_modify_locked_line(4, Role::CoHost, Role::CoHost.default_perm_mask(), 2));
        assert!(can_modify_locked_line(5, Role::Viewer, PERM_NONE, 0));
    }
}
