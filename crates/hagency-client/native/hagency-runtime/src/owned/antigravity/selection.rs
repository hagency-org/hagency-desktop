use crate::acp::{Error, schema::SessionConfigOption, session::SessionDriver};
use tokio::io::{AsyncRead, AsyncWrite};

fn option_id(options: &[SessionConfigOption], key: &str) -> Result<String, Error> {
    options
        .iter()
        .find(|o| o.id == key)
        .or_else(|| options.iter().find(|o| o.category.as_deref() == Some(key)))
        .map(|o| o.id.clone())
        .ok_or(Error::Unsupported)
}

pub(super) async fn apply<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, E: AsyncRead + Unpin>(
    wire: &mut SessionDriver<R, W, E>,
    model: &str,
    effort: &str,
) -> Result<(), Error> {
    let effort = (!matches!(effort, "" | "none")).then_some(effort);
    // Some providers encode reasoning in the model ID. A plain model still
    // needs a separate thought_level RPC when the user chose an effort.
    let target = wire.models().and_then(|state| {
        let has = |id: &str| state.available_models.iter().any(|m| m.model_id == id);
        if let Some(level) = effort {
            let id = format!("{model}-{level}");
            if has(&id) {
                return Some((id, true));
            }
        }
        if has(model) {
            return Some((model.to_owned(), false));
        }
        if effort.is_some() {
            return None;
        }
        ["medium", "high", "low", "xhigh", "max"]
            .iter()
            .map(|level| format!("{model}-{level}"))
            .find(|id| has(id))
            .map(|id| (id, true))
    });
    if let Some((id, combined)) = target {
        if wire.models().and_then(|s| s.current_model_id.as_deref()) != Some(id.as_str()) {
            wire.session_set_model(&id).await?;
        }
        if combined {
            return Ok(());
        }
    } else {
        let id = option_id(wire.config_options(), "model")?;
        wire.session_set_config_option(&id, model.into(), None)
            .await?;
    }
    if let Some(level) = effort {
        let id = option_id(wire.config_options(), "thought_level")?;
        wire.session_set_config_option(&id, level.into(), None)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::schema::{ImplementationInfo, NewSessionRequest};
    use serde_json::{Value, json};

    // Exercise the ACP driver with scripted replies and inspect the emitted RPCs.
    async fn select(session: Value, replies: &[Value]) -> (Result<(), Error>, Vec<Value>) {
        let mut frames = format!(
            "{}\n{}\n",
            json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}),
            json!({"jsonrpc":"2.0","id":2,"result":session})
        );
        for (n, reply) in replies.iter().enumerate() {
            let mut frame = reply.clone();
            frame["jsonrpc"] = json!("2.0");
            frame["id"] = json!(n + 3);
            frames.push_str(&format!("{frame}\n"));
        }
        let mut sent = Vec::new();
        let mut wire = SessionDriver::new(
            frames.as_bytes(),
            &mut sent,
            tokio::io::empty(),
            Default::default(),
            Default::default(),
        )
        .unwrap();
        wire.initialize(ImplementationInfo {
            name: "test".into(),
            title: None,
            version: "1".into(),
        })
        .await
        .unwrap();
        wire.session_new(NewSessionRequest {
            cwd: std::env::temp_dir().display().to_string(),
            additional_directories: vec![],
            mcp_servers: vec![],
            system_prompt: None,
            meta: None,
        })
        .await
        .unwrap();
        let result = apply(&mut wire, "requested", "high").await;
        drop(wire);
        let calls = String::from_utf8(sent)
            .unwrap()
            .lines()
            .skip(2)
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        (result, calls)
    }

    #[tokio::test]
    async fn antigravity_selection_requires_acknowledgement() {
        let refused = json!({"error":{"code":-32603,"message":"refused"}});
        let ok = json!({"result":{}});
        let combined = json!({"sessionId":"s","models":{"currentModelId":"old","availableModels":[
            {"modelId":"requested-high","name":"High"}]}});
        let (result, calls) = select(combined.clone(), std::slice::from_ref(&refused)).await;
        assert!(matches!(result, Err(Error::Rpc { .. })));
        assert_eq!(calls[0]["params"]["modelId"], "requested-high");
        assert!(select(combined, std::slice::from_ref(&ok)).await.0.is_ok());
        let options = json!({"sessionId":"s","configOptions":[
            {"id":"provider_model","category":"model","name":"Model","type":"select","currentValue":"old"},
            {"id":"thought_level","name":"Effort","type":"select","currentValue":"low"}]});
        let (result, calls) = select(options.clone(), std::slice::from_ref(&refused)).await;
        assert!(matches!(result, Err(Error::Rpc { .. })));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["params"]["configId"], "provider_model");
        let (result, calls) = select(options.clone(), &[ok.clone(), refused]).await;
        assert!(matches!(result, Err(Error::Rpc { .. })));
        assert_eq!(calls[1]["params"]["value"], "high");
        assert!(select(options, &[ok.clone(), ok]).await.0.is_ok());
    }

    #[tokio::test]
    async fn antigravity_selection_rejects_missing_model_or_effort() {
        assert_eq!(
            select(json!({"sessionId":"s"}), &[]).await.0,
            Err(Error::Unsupported)
        );
        let mut base = json!({"sessionId":"s","models":{"currentModelId":"requested",
            "availableModels":[{"modelId":"requested","name":"Base"}]}});
        assert_eq!(select(base.clone(), &[]).await.0, Err(Error::Unsupported));
        base["configOptions"] =
            json!([{"id":"thought_level","name":"Effort","type":"select","currentValue":"low"}]);
        let (result, calls) = select(base, &[json!({"result":{}})]).await;
        assert!(result.is_ok());
        assert_eq!(calls[0]["params"]["configId"], "thought_level");
    }
}
