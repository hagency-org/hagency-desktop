//! Typed, consented tool-status and saved-rule navigation; no approval verdicts.
use super::Value;
use ::hagency::native_owner::ToolApprovalLookup;

pub(super) const LIST: &str = "hagency.tool_approvals.list";
pub(super) const GET: &str = "hagency.tool_approvals.get";
pub(crate) const OPEN: &str = "hagency.tool_approvals.open";
pub(super) const GRANTS: &str = "hagency.tool_grants.list";
pub(super) const REVOKE: &str = "hagency.tool_grants.revoke";

/// Host-resolved navigation only. The native approval inbox revalidates the
/// current account's Matrix markers; opening it never submits a decision.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolApprovalTarget {
    v: u8,
    pub account: ruma::OwnedUserId,
    resource_id: String,
    approval_id: String,
    pub project_room_id: ruma::OwnedRoomId,
}
impl ToolApprovalTarget {
    pub(crate) fn from_reply(value: &Value, account: &str) -> Result<Self, String> {
        let target: Self = serde_json::from_value(value.clone())
            .map_err(|_| "management_invalid_result".to_owned())?;
        if target.v != 1 || target.account.as_str() != account {
            return Err("management_scope_changed".into());
        }
        ToolApprovalLookup {
            resource_id: target.resource_id.clone(),
            approval_id: target.approval_id.clone(),
        }
        .validate()
        .map_err(|_| "management_invalid_result".to_owned())?;
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn tool_approval_destination_is_closed_and_account_bound() {
        let value = json!({"v":1,"account":"@owner:matrix.test","resourceId":"resource",
            "approvalId":"approval","projectRoomId":"!project:matrix.test"});
        let target = ToolApprovalTarget::from_reply(&value, "@owner:matrix.test").unwrap();
        assert_eq!(target.project_room_id.as_str(), "!project:matrix.test");
        assert!(ToolApprovalTarget::from_reply(&value, "@other:matrix.test").is_err());
        for field in ["url", "choice", "roomId", "token"] {
            let mut forged = value.clone();
            forged[field] = json!("forged");
            assert!(ToolApprovalTarget::from_reply(&forged, "@owner:matrix.test").is_err());
        }
        for (field, replacement) in [
            ("v", json!(2)),
            ("approvalId", json!("../private")),
            ("projectRoomId", json!("https://matrix.test")),
        ] {
            let mut malformed = value.clone();
            malformed[field] = replacement;
            assert!(ToolApprovalTarget::from_reply(&malformed, "@owner:matrix.test").is_err());
        }
    }
}
