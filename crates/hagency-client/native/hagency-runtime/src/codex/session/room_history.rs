//! The single host-owned, read-only conversation tool. No model-supplied room,
//! credentials, URL or filesystem path can cross this interface.
use super::{Error, valid_id};
use crate::codex::RequestId;
use serde_json::Value;

pub use crate::room_tools::{ROOM_HISTORY_TOOL, ROOM_HISTORY_RESULT_BYTES};

#[derive(Clone)]
pub struct RoomHistoryCall {
    pub(crate) id: RequestId,
    pub(crate) thread: String,
    pub(crate) turn: String,
    pub(super) root: bool,
    pub operation: crate::room_tools::RoomOperation,
    pub cursor: Option<String>,
}

impl RoomHistoryCall {
    pub fn thread_id(&self) -> &str {
        &self.thread
    }
    pub fn turn_id(&self) -> &str {
        &self.turn
    }
    pub fn is_root(&self) -> bool {
        self.root
    }
    pub(super) fn parse(id: RequestId, params: &Value, files: bool) -> Result<Self, Error> {
        if !params["tool"].as_str().is_some_and(|name|crate::room_tools::shared_names().any(|n|n==name))
            || params.get("namespace").is_some_and(|v| !v.is_null())
        {
            return Err(Error::UnsupportedRequest);
        }
        valid_id(params["callId"].as_str().ok_or(Error::Malformed)?)?;
        let tools = if files {
            crate::room_tools::RoomTools::history_and_files()
        } else {
            crate::room_tools::RoomTools::history()
        }
        .with_shared_reads();
        let operation = tools
            .parse(
                params["tool"].as_str().ok_or(Error::Malformed)?,
                &params["arguments"],
            )
            .map_err(|e| match e {
                crate::room_tools::Error::Unsupported => Error::UnsupportedRequest,
                crate::room_tools::Error::Malformed => Error::Malformed,
            })?;
        let cursor=match &operation {crate::room_tools::RoomOperation::History{cursor}=>cursor.clone(),_=>None};
        let thread = params["threadId"].as_str().ok_or(Error::Scope)?;
        let turn = params["turnId"].as_str().ok_or(Error::Scope)?;
        valid_id(thread)?;
        valid_id(turn)?;
        Ok(Self {
            id,
            thread: thread.into(),
            turn: turn.into(),
            root: false,
            operation,
            cursor,
        })
    }
}

pub(super) fn definitions(files:bool) -> Vec<Value> {
    use crate::room_tools::{RoomTools,ROOM_FILE_TOOLS};
    let tools=if files{RoomTools::history_and_files()}else{RoomTools::history()};
    tools.with_shared_reads().definitions().into_iter().filter(|d|!ROOM_FILE_TOOLS.contains(&d["name"].as_str().unwrap())).map(|mut tool|{
        tool.as_object_mut().unwrap().remove("annotations");
        tool["type"]="function".into();
        tool
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn room_history_tool_rejects_room_substitution_and_arbitrary_arguments() {
        let mut p = json!({"threadId":"thread","turnId":"turn","tool":ROOM_HISTORY_TOOL,"callId":"call_1","arguments":{"cursor":null}});
        assert!(RoomHistoryCall::parse(RequestId::Number(1), &p, false).is_ok());
        p["arguments"]["roomId"] = "!other:example.test".into();
        assert!(matches!(RoomHistoryCall::parse(RequestId::Number(1), &p, false).unwrap().operation,crate::room_tools::RoomOperation::Invalid{..}));
        p["tool"] = "react_to_message".into();
        p["arguments"] = json!({"bad":1});
        assert!(matches!(RoomHistoryCall::parse(RequestId::Number(1), &p, false), Err(Error::UnsupportedRequest)));
        assert!(matches!(RoomHistoryCall::parse(RequestId::Number(1), &p, true).unwrap().operation, crate::room_tools::RoomOperation::Invalid{..}));
        p["arguments"] = json!({"cursor":null});
        p["tool"] = "send_message".into();
        assert!(RoomHistoryCall::parse(RequestId::Number(1), &p, true).is_err());
    }
}
