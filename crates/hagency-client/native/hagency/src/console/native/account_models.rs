//! The models of the owner's own coding-agent account: Claude Code's
//! configuration, the Codex CLI's sign-in or an Octos profile.
use super::{NativeManagement, NativeError, AccountModelQuery, failure, management::store_error};
use serde_json::Value;
impl NativeManagement {
    pub async fn account_models(&self, input: AccountModelQuery) -> Result<Value, NativeError> {
        input.validate().map_err(store_error)?;
        if input.account_id == super::claude_account::ACCOUNT {
            return self.claude_account_models(input).await;
        }
        if input.account_id == super::antigravity_account::ACCOUNT {
            return self.antigravity_account_models(input).await;
        }
        if input.account_id == super::codex_account::ACCOUNT {
            return self.codex_account_models(input).await;
        }
        if super::octos_account::is_octos_account(&input.account_id) {
            return self.octos_account_models(input).await;
        }
        // Separate Codex sign-in folders are no longer accounts with models.
        Err(failure(404, "management_not_found"))
    }
}
