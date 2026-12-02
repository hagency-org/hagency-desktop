//! Closed account selections: reads of the owner's own coding-agent accounts
//! and their models. Each agent's own CLI signs it in; Hagency does not.
use super::{parse, Value};
use ::hagency::native_owner::AccountInventoryQuery;

pub(super) const LIST: &str = "hagency.accounts.list";
pub(super) const GET: &str = "hagency.accounts.get";

pub(super) fn query(service: &str, args: Value) -> Result<Option<AccountInventoryQuery>, String> {
    if !matches!(service, LIST | GET) { return Ok(None); }
    let input: AccountInventoryQuery = parse(args)?;
    input.validate().map_err(|_| "invalid_management_arguments".to_owned())?;
    if (service == GET) != input.id.is_some() {return Err("invalid_management_arguments".into());}
    Ok(Some(input))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::hagency::{permissions, ManagementPermission};
    use crate::miniapps::InstanceId;
    use serde_json::json;
    use std::time::{Duration, Instant};

    #[test]
    fn account_inventory_is_a_closed_read_grant() {
        assert!(query(LIST,json!({})).unwrap().is_some());
        assert!(query(GET,json!({"id":"account_original","after":"resource_1"})).is_ok());
        assert!(query(LIST,json!({"id":"account_original"})).is_err());
        assert!(query(GET,json!({})).is_err());
        for field in ["owner","profile","path","url","token","credentialRef","retire","commandId"] {
            let mut input=json!({"id":"account_original"});input[field]=json!("forged");
            assert!(query(GET,input).is_err());
        }
        for id in ["", "../private", "two\nlines"] { assert!(query(GET,json!({"id":id})).is_err()); }
        let authority=rinx_miniapp_core::SessionAuthority::default();
        for service in [LIST, GET] {
            let lease=authority.issue(InstanceId {app:octosense_app_contract::hagency::APP_ID.into(),account:"@owner:test".into(),room:None,generation:1},[service.to_owned()].into_iter().collect(),Default::default(),Instant::now()+Duration::from_secs(60));
            assert_eq!(permissions(&lease),vec![ManagementPermission::ReadAccounts]);
            assert!(octosense_app_contract::hagency::SERVICES.contains(&service));
            assert!(octosense_app_contract::KNOWN_CAPABILITIES.contains(&service));
            assert!(octosense_app_contract::hagency::words(service).is_some());
        }
    }
}

pub(super) const MODELS:&str="hagency.accounts.models";
pub(super) fn models(service:&str,args:Value)->Result<Option<::hagency::native_owner::AccountModelQuery>,String>{
    if service!=MODELS {return Ok(None);}
    let query: ::hagency::native_owner::AccountModelQuery=parse(args)?;
    query.validate().map_err(|_|"invalid_management_arguments".to_owned())?;
    Ok(Some(query))
}
#[cfg(test)]
mod model_tests {
    use super::*;
    use crate::host::hagency::{permissions,ManagementPermission};
    use crate::miniapps::InstanceId;
    use serde_json::json;
    use std::time::{Duration,Instant};
    #[test]
    fn account_models_grant_has_no_login_enrollment_or_path_authority(){
        let valid=json!({"accountId":"account_selected","expectedRevision":"a".repeat(64)});
        assert!(models(MODELS,valid.clone()).unwrap().is_some());
        for field in ["path","profile","owner","commandId","runtime","executable","credentialRef","url","token"]{
            let mut value=valid.clone();value[field]=json!("forged");assert!(models(MODELS,value).is_err());
        }
        let authority=rinx_miniapp_core::SessionAuthority::default();
        let lease=authority.issue(InstanceId{app:octosense_app_contract::hagency::APP_ID.into(),account:"@owner:test".into(),room:None,generation:1},[MODELS.to_owned()].into_iter().collect(),Default::default(),Instant::now()+Duration::from_secs(60));
        assert_eq!(permissions(&lease),vec![ManagementPermission::ReadAccountModels]);
        assert!(octosense_app_contract::hagency::SERVICES.contains(&MODELS));assert!(octosense_app_contract::KNOWN_CAPABILITIES.contains(&MODELS));assert!(octosense_app_contract::hagency::words(MODELS).is_some());
    }
}
