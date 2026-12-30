//! Codex envelope adapter for the common host-bound room file operations.
use super::{Error, valid_id};
use crate::codex::RequestId;
use serde_json::Value;
pub use crate::room_tools::{RoomFileOperation, ROOM_FILE_TOOLS, ROOM_FILE_RESULT_BYTES};

#[derive(Clone)]
pub struct RoomFileCall {
    pub(crate) id: RequestId,
    pub(crate) thread: String,
    pub(crate) turn: String,
    pub operation: RoomFileOperation,
}
impl RoomFileCall {
    pub(super) fn parse(id: RequestId, params: &Value) -> Result<Self, Error> {
        if params.get("namespace").is_some_and(|v| !v.is_null()) {
            return Err(Error::UnsupportedRequest);
        }
        valid_id(params["callId"].as_str().ok_or(Error::Malformed)?)?;
        let thread = params["threadId"]
            .as_str()
            .ok_or(Error::Malformed)?
            .to_owned();
        let turn = params["turnId"]
            .as_str()
            .ok_or(Error::Malformed)?
            .to_owned();
        valid_id(&thread)?;
        valid_id(&turn)?;
        use crate::room_tools::{RoomTools,RoomOperation};
        let name=params["tool"].as_str().ok_or(Error::Malformed)?;
        let operation=match RoomTools::history_and_files().parse(name,&params["arguments"]){
            Ok(RoomOperation::Invalid{tool,reason})=>RoomFileOperation::Invalid{tool:ROOM_FILE_TOOLS.iter().position(|n|*n==tool).ok_or(Error::Malformed)?,reason},
            Ok(RoomOperation::File(op))=>op,
            _=>return Err(Error::UnsupportedRequest),
        };
        Ok(Self {
            id,
            thread,
            turn,
            operation,
        })
    }
}

pub(super) fn definitions() -> Vec<Value> {
    crate::room_tools::file_definitions()
        .into_iter()
        .map(|mut tool| {
            tool["type"] = "function".into();
            tool
        })
        .collect()
}
