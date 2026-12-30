//! Room-visible tool observations. A call is not evidence that it succeeded.
//! Never copy output, patch bodies, stdin, prompts or arbitrary arguments.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_ACTIVITY: usize = 12;
const MAX_SUMMARY_BYTES: usize = 192;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Activity {
    at_secs: u64,
    summary: String,
}

fn unsafe_char(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn field<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| input[*key].as_str().filter(|v| !v.is_empty()))
}

fn path_label(path: &str) -> String {
    // Remove query/fragment before taking path components: a query can
    // itself contain slashes. Keep at most two components of a local path.
    if path.contains("://") { return "file".into(); }
    let path = path.split(['?', '#']).next().unwrap_or("");
    let path = super::step::file(&super::redact(path));
    if path.is_empty() { "file".into() } else { path }
}

fn command_label(command: &str) -> String {
    // Positional arguments can be secrets even if they have no recognizable
    // token shape. Show a command and common subcommands, never arbitrary data.
    let line = super::step::unwrap_shell(command).lines().next().unwrap_or("");
    let scrubbed = super::redact(line);
    let mut words = scrubbed.split_whitespace().skip_while(|w| w.contains('='));
    let Some(program) = words.next() else { return "Shell".into() };
    let program = program.rsplit(['/', '\\']).next().unwrap_or("");
    if !identifier(program) { return "Shell".into(); }
    let mut label = format!("Run {program}");
    for arg in words.take(2) {
        if !matches!(arg, "status" | "diff" | "add" | "show" | "log" | "branch" | "commit"
            | "checkout" | "push" | "pull" | "fetch" | "clone" | "restore" | "reset"
            | "test" | "run" | "build" | "install" | "check" | "lint" | "fmt" | "ci"
            | "pr" | "issue" | "create" | "view" | "list" | "update" | "init") { break; }
        label.push(' ');
        label.push_str(arg);
    }
    label
}

fn identifier(text: &str) -> bool {
    !text.is_empty() && text.len() <= 64
        && text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn files<'a>(action: &str, paths: impl Iterator<Item = &'a str>) -> String {
    let mut paths = paths.filter(|p| !p.is_empty());
    let mut label = action.to_owned();
    for index in 0..3 {
        let Some(path) = paths.next() else { return label };
        label.push_str(if index == 0 { " " } else { ", " });
        label.push_str(&path_label(path));
    }
    if paths.next().is_some() { label.push_str(", ..."); }
    label
}

impl Activity {
    fn new(label: &str) -> Self {
        let mut summary: String = super::redact(label).chars().filter(|c| !unsafe_char(*c)).collect();
        if summary.len() > MAX_SUMMARY_BYTES {
            let mut end = MAX_SUMMARY_BYTES - 3;
            while !summary.is_char_boundary(end) { end -= 1; }
            summary.truncate(end);
            summary.push_str("...");
        }
        Self {
            at_secs: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
            summary,
        }
    }

    pub fn summary(&self) -> &str { &self.summary }
    pub fn at_secs(&self) -> u64 { self.at_secs }
    pub fn valid(&self) -> bool {
        self.at_secs <= 253_402_300_799 && !self.summary.is_empty()
            && self.summary.len() <= MAX_SUMMARY_BYTES && !self.summary.chars().any(unsafe_char)
            && super::redact(&self.summary) == self.summary
    }

    pub fn codex(item: &Value) -> Option<Self> {
        match item["type"].as_str()? {
            "commandExecution" => Some(Self::tool("shell", item, &[])),
            "fileChange" => Some(Self::new(&files("Change", item["changes"].as_array()?.iter()
                .filter_map(|change| change["path"].as_str())))),
            "mcpToolCall" | "dynamicToolCall" => Some(Self::tool(item["tool"].as_str()?, &Value::Null, &[])),
            "webSearch" => Some(Self::new("Web search")),
            _ => None,
        }
    }

    pub fn acp(info: &crate::acp::schema::ToolCallInfo) -> Self {
        // A title may contain raw arguments. Only use a structured name or kind.
        use crate::acp::schema::ToolKind;
        let name = info.name.as_deref().unwrap_or(match info.kind {
            Some(ToolKind::Read) => "read",
            Some(ToolKind::Edit) => "edit",
            Some(ToolKind::Delete) => "delete",
            Some(ToolKind::Move) => "move",
            Some(ToolKind::Execute) => "execute",
            _ => "tool",
        });
        let input = info.raw_input.as_ref().or(info.args.as_ref()).unwrap_or(&Value::Null);
        let paths: Vec<_> = info.locations.iter().take(4).map(|l| l.path.as_str()).collect();
        Self::tool(name, input, &paths)
    }

    /// Extract only known fields from Claude, ACP or Octos tool inputs.
    pub fn tool(name: &str, input: &Value, locations: &[&str]) -> Self {
        let name = name.rsplit("__").next().unwrap_or("").rsplit('.').next().unwrap_or("");
        let label = match name.to_ascii_lowercase().as_str() {
            "bash" | "shell" | "execute" | "run_command" | "exec_command" => {
                let mut label = command_label(field(input, &["command", "cmd", "CommandLine"]).unwrap_or(""));
                if let Some(cwd) = field(input, &["cwd", "workdir", "Cwd"]) {
                    label.push_str(" in ");
                    label.push_str(&path_label(cwd));
                }
                label
            }
            "apply_patch" => {
                let headers = input["patch"].as_str().unwrap_or("").lines().filter_map(|line| {
                    ["*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: "]
                        .iter().find_map(|prefix| line.strip_prefix(prefix))
                });
                files("Patch", field(input, &["path"]).into_iter().chain(headers))
            }
            "read" | "view_file" | "write" | "write_to_file" | "edit" | "multiedit" | "notebookedit"
            | "replace_file_content" | "multi_replace_file_content" | "delete" | "move" => {
                let path = field(input, &["file_path", "notebook_path", "path", "AbsolutePath", "TargetFile"]);
                files(name, path.into_iter().chain(locations.iter().copied().filter(|p| Some(*p) != path)))
            }
            _ if identifier(name) => files(name, locations.iter().copied()),
            _ => "Tool call".into(),
        };
        Self::new(&label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_text::LiveText;
    use serde_json::json;

    #[test]
    fn local_tool_history_is_opt_in_deduplicated_and_retains_the_tail() {
        let text = LiveText::default();
        let add = |id: usize| text.observe_tool(&id.to_string(), || Some(
            Activity::tool("Write", &json!({"file_path":format!("src/{id}.rs")}), &[])
        ));
        add(0);
        assert!(text.progress().2.is_empty());
        text.enable_local_activity();
        for i in 0..MAX_ACTIVITY+5 { add(i); add(i); }
        let (_, count, rows) = text.progress();
        assert_eq!(count as usize, MAX_ACTIVITY + 5);
        assert_eq!(rows.len(), MAX_ACTIVITY);
        assert_eq!(rows[0].summary(), "Write src/5.rs");
        assert!(rows.iter().all(|r| r.valid() && r.at_secs() > 0));
        assert!(text.since(0).is_some());
        let revision = text.since(0).unwrap().0;
        add(MAX_ACTIVITY+4);
        assert!(text.since(revision).is_none());
    }

    #[test]
    fn late_acp_locations_enrich_one_call_without_exposing_its_title_or_output() {
        let text = LiveText::default();
        text.enable_local_activity();
        let mut info: crate::acp::schema::ToolCallInfo = serde_json::from_value(json!({
            "toolCallId":"a","kind":"edit","title":"secret123","rawOutput":"secret123"
        })).unwrap();
        text.observe_tool("a", || Some(Activity::acp(&info)));
        info.locations.push(crate::acp::schema::ToolCallLocation { path: "/home/private/src/out.rs".into(), line: None });
        text.observe_tool("a", || Some(Activity::acp(&info)));
        let (_, count, rows) = text.progress();
        assert_eq!((count, rows.len()), (1, 1));
        assert_eq!(rows[0].summary(), "edit src/out.rs");
    }

    #[test]
    fn provider_summaries_omit_output_credentials_and_tool_payloads() {
        let codex = json!({"type":"commandExecution","command":"bash -lc 'git status --token secret123'",
            "cwd":"/Users/alice/owner_1/repo/src","aggregatedOutput":"secret123"});
        let changes = json!({"type":"fileChange","changes":[
            {"path":"/home/alice/repo/test.db","diff":"secret123"},{"path":"src/main.rs"}]});
        let rows = [
            Activity::codex(&codex).unwrap(),
            Activity::codex(&changes).unwrap(),
            Activity::tool("Read", &json!({"file_path":"src/lib.rs?access_token=secret123"}), &[]),
            Activity::tool("Bash", &json!({"command":"TOKEN=secret123 curl -H 'Authorization: Bearer secret123'"}), &[]),
            Activity::tool("run_command", &json!({"CommandLine":"git diff","Cwd":"/home/alice/app/src"}), &[]),
            Activity::tool("edit", &Value::Null, &["dir/other.rs"]),
            Activity::tool("hagency.exec_command", &json!({"cmd":"echo secret123","workdir":"a/b"}), &[]),
            Activity::tool("hagency.apply_patch", &json!({"patch":"*** Begin Patch\n*** Update File: dir/path\n+secret123\n*** End Patch"}), &[]),
            Activity::tool("hagency.write_stdin", &json!({"chars":"secret123"}), &[]),
        ];
        for row in &rows {
            assert!(row.valid(), "{row:?}");
            for bad in ["secret123", "alice", "owner_1", "access_token", "Bearer"] {
                assert!(!row.summary().contains(bad), "{row:?}");
            }
        }
        assert_eq!(rows[0].summary(), "Run git status in repo/src");
        assert_eq!(rows[1].summary(), "Change repo/test.db, src/main.rs");
        assert_eq!(rows[2].summary(), "Read src/lib.rs");
        assert_eq!(rows[4].summary(), "Run git diff in app/src");
        assert_eq!(rows[5].summary(), "edit dir/other.rs");
        assert_eq!(rows[6].summary(), "Run echo in a/b");
        assert_eq!(rows[7].summary(), "Patch dir/path");
        assert!(Activity::codex(&json!({"type":"agentMessage","text":"private"})).is_none());
        let path = "📝".repeat(300);
        let long = Activity::tool("edit", &Value::Null, &[&path, &path, &path, &path]);
        assert!(long.valid() && long.summary().len() <= MAX_SUMMARY_BYTES);
    }
}
