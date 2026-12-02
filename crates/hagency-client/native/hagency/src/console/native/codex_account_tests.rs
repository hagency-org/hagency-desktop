//! The owner's own Codex sign-in as the account pools are made from. The child
//! process owns CODEX_HOME, so the person's own Codex is never read, and the
//! offline fixture has no sign-in method: Hagency only connects a sign-in the
//! owner made with the Codex CLI.
use super::*;
use hagency_store::management::{AccountInventoryQuery, AccountModelQuery, AccountSummary};

const ACCOUNT: &str = "account_codex";

fn executable(f: &Fixture) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = f._root.path().join("offline-codex");
    std::fs::write(&path, r#"#!/usr/bin/env python3
import json,os,sys
assert not any(k in os.environ for k in ['OPENAI_API_KEY','CODEX_API_KEY','AZURE_OPENAI_API_KEY'])
for line in sys.stdin:
 r=json.loads(line);i=r.get('id');m=r.get('method')
 if i is None:continue
 if m=='initialize':v={'userAgent':'fixture/0.167.0'}
 elif m=='config/read':v={'config':{'model_provider':'openai','chatgpt_base_url':'https://chatgpt.com/backend-api'}}
 else:raise Exception('No sign-in, account, model, inference or credential operation is expected')
 print(json.dumps({'id':i,'result':v}),flush=True)
"#).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    *f.owner.0.account_logins.executable.lock().unwrap() = Some(path.clone());
    path
}

#[test]
fn codex_account_is_listed_once_connected_and_reads_the_owners_own_codex() {
    const CHILD: &str = "HAGENCY_CODEX_ACCOUNT_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("codex");
        std::fs::create_dir_all(&home).unwrap();
        let module = module_path!()
            .strip_prefix("hagency::")
            .unwrap_or(module_path!());
        let test = format!("{module}::codex_account_is_listed_once_connected_and_reads_the_owners_own_codex");
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(test)
            .arg("--nocapture")
            .arg("--test-threads=1")
            .env(CHILD, "1")
            .env("CODEX_HOME", &home)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && stdout.contains("CODEX_ACCOUNT_FIXTURE_COMPLETE"),
            "{}\n{}",
            stdout,
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let home = std::path::PathBuf::from(std::env::var_os("CODEX_HOME").unwrap())
        .canonicalize()
        .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let f = Fixture::empty_current().await;
        executable(&f);
        let mut package = package(93);
        package.permissions.extend([
            Permission::ReadAccounts,
            Permission::ReadAccountModels,
            Permission::ReadResources,
        ]);
        let m = f.owner.management(package).await.unwrap();
        let listed = |accounts: &[AccountSummary]| accounts.iter().any(|a| a.id == ACCOUNT);
        let models = |revision: &str| AccountModelQuery {
            account_id: ACCOUNT.into(),
            expected_revision: revision.into(),
        };

        // Not connected for local Agents: there is no such account to make pools from.
        let page = m
            .account_inventory(AccountInventoryQuery { id: None, after: None })
            .await
            .unwrap();
        assert!(!listed(&page.accounts));
        let refused = m.account_models(models(&"0".repeat(64))).await.unwrap_err();
        assert_eq!(refused.code, "provider_profile_mismatch");

        // Connected as "Connect my local account" records it.
        let console = &f.owner.0.host.console;
        let device = console.authorized_device().await.unwrap();
        let root = console.0.server_login.state_directory().unwrap();
        let paths = crate::console::owner_provider::paths(
            &root,
            device.origin(),
            device.issuer(),
            device.subject(),
            device.owner_mxid(),
        )
        .unwrap();
        assert!(!paths.shared);
        let choice = paths.home.parent().unwrap().join("provider-choice.json");
        {
            use std::os::unix::fs::OpenOptionsExt;
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&choice)
                .unwrap();
            file.write_all(json!({"version":1,"home":home.to_string_lossy()}).to_string().as_bytes())
                .unwrap();
        }
        let page = m
            .account_inventory(AccountInventoryQuery { id: None, after: None })
            .await
            .unwrap();
        let account = page
            .accounts
            .iter()
            .find(|a| a.id == ACCOUNT)
            .expect("the connected Codex sign-in is an account");
        assert_eq!(account.kind, "local_configuration");
        assert_eq!(account.runtime, "codex");
        assert_eq!(account.state, "active");
        assert_eq!(account.resource_count, 0);
        assert!(page.accounts.iter().all(|a| !(a.kind == "resource_binding" && a.runtime == "codex")));
        let public = serde_json::to_string(&page.accounts).unwrap();
        assert!(!public.contains(home.to_str().unwrap()) && !public.contains("owner@example.test"));
        let detail = m
            .account_inventory(AccountInventoryQuery { id: Some(ACCOUNT.into()), after: None })
            .await
            .unwrap();
        assert_eq!(detail.account.unwrap().id, ACCOUNT);

        // Its models are read from the owner's own Codex as it is now, under the
        // guard local Agents use: a configuration Hagency cannot use safely (this
        // fixture has none of Hagency's sealed settings) is refused, not read
        // around. Only the owner's own Codex home is checked this way.
        let revision = account.revision.clone().unwrap();
        let guarded = m.account_models(models(&revision)).await.unwrap_err();
        assert_eq!(guarded.code, "local_codex_configuration_unsupported");
        let stale = m.account_models(models(&"f".repeat(64))).await.unwrap_err();
        assert_eq!(stale.code, "provider_account_changed");

        // Disconnected again: the account is gone, its pools are left as they are.
        std::fs::remove_file(&choice).unwrap();
        let page = m
            .account_inventory(AccountInventoryQuery { id: None, after: None })
            .await
            .unwrap();
        assert!(!listed(&page.accounts));
        f.stop().await;
        println!("CODEX_ACCOUNT_FIXTURE_COMPLETE");
    });
}
