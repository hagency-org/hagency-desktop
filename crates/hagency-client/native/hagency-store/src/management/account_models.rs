//! The account, and its revision as read, that a pool is made from.
use super::*;
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountModelQuery {
    pub account_id: String,
    pub expected_revision: String,
}
impl AccountModelQuery {
    pub fn validate(&self) -> Result<(), Error> {
        identifier(&self.account_id, 128)?;
        if self.expected_revision.len() != 64
            || !self
                .expected_revision
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
        {
            return Err(hagency_core::InvalidInput("invalid account revision").into());
        }
        Ok(())
    }
}
