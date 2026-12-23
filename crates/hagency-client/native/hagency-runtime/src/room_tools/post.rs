use super::*;
pub(super) const TOOLS: [&str; 1] = ["react_to_message"];

#[derive(Clone, Deserialize)]
#[serde(
    tag = "tool",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Post {
    ReactToMessage {
        event_id: Option<String>,
        emoji: String,
    },
}
impl Post {
    pub fn name(&self) -> &'static str {
        match self {
            Self::ReactToMessage { .. } => TOOLS[0],
        }
    }
}
pub(super) fn definitions() -> Vec<Value> {
    vec![
        json!({"name":TOOLS[0],"description":"React once to a message in this room (default: trigger). Three distinct reactions per turn.","inputSchema":{"type":"object","properties":{"event_id":{"type":["string","null"],"maxLength":255,"pattern":"^[$]\\S+$"},"emoji":{"type":"string","minLength":1,"maxLength":16,"description":"One standard emoji, up to 16 UTF-8 bytes"}},"required":["emoji"],"additionalProperties":false}}),
    ]
}
pub(super) fn parse(name: &str, args: &Value) -> Result<Post, Error> {
    if !args.is_object() {
        return Err(Error::Malformed);
    }
    let op: Post = serde_json::from_value(json!({"tool":name,"arguments":args}))
        .map_err(|_| Error::Malformed)?;
    let valid = match &op {
        Post::ReactToMessage { event_id, emoji } => {
            // Single glyph sequences from the desktop's Unicode catalog (src/shared/emoji_keywords.tsv), restricted to 16 bytes.
            event_id.as_ref().is_none_or(|id| {
                id.starts_with('$')
                    && (2..=255).contains(&id.len())
                    && !id.contains(|c: char| c.is_control() || c.is_whitespace())
            }) && !emoji.is_empty()
                && emoji.len() <= 16
                && include_str!("emoji.txt").lines().any(|e| {
                    e == emoji || e.strip_suffix('️') == Some(emoji.as_str()) && !emoji.is_ascii()
                })
        }
    };
    valid.then_some(op).ok_or(Error::Malformed)
}

#[test]
fn reaction_is_one_emoji() {
    for e in ["✅", "❤️", "👍🏽", "🇨🇳", "👩‍💻"] {
        assert!(parse(TOOLS[0], &json!({"emoji":e})).is_ok(), "{e}");
    }
    for e in ["", "hi", "中文", "👍👍", "💬\n", "👩‍👩‍👧‍👦"] {
        assert!(parse(TOOLS[0], &json!({"emoji":e})).is_err());
    }
}

#[test]
fn wall_schedule() {
    use hagency_core::wall_clock::*;
    assert_eq!(
        at("2026-01-01T09:00", Some("Asia/Shanghai")).unwrap().0,
        at("2026-01-01T01:00:00Z", None).unwrap().0
    );
    assert!(at("2026-03-08T02:30", Some("America/New_York")).is_none());
    let start = at("2026-03-07T09:01", Some("America/New_York")).unwrap().0;
    assert_eq!(
        next_cron("0 9 * * *", "America/New_York", start),
        Some(start + 23 * 3600 - 60)
    );
    assert!(next_cron("*/0 * * * *", "UTC", start).is_none());
    let tools = RoomTools::personal();
    assert!(matches!(
        tools.parse(
            "schedule_wakeup",
            &json!({"note":"go","cron":"*/10 * * * *","replace_wakeup_id":"wk_1"})
        ),
        Ok(RoomOperation::Timer(
            RoomTimerOperation::ScheduleWakeup { .. }
        ))
    ));
    assert!(matches!(
        tools.parse(
            "schedule_wakeup",
            &json!({"note":"go","cron":"* * * * *","delay_seconds":60})
        ),
        Ok(RoomOperation::Timer(RoomTimerOperation::Invalid { .. }))
    ));
}

#[test]
fn archive_and_revision_are_explicit_and_personal_only() {
    let personal = RoomTools::personal();
    let shared = RoomTools::history_and_files().with_shared_reads();
    for (tool, args) in [
        (
            "skill_propose",
            json!({"name":"release","action":"archive","reason":"retired"}),
        ),
        (
            "memory_propose",
            json!({"replaces_id":"m-a","action":"archive","reason":"old"}),
        ),
        (
            "memory_propose",
            json!({"replaces_id":"m-a","text":"new","reason":"correction"}),
        ),
        ("silence_wakeup_turn", json!({"reason":"no changes"})),
    ] {
        assert!(matches!(
            personal.parse(tool, &args),
            Ok(RoomOperation::Memory(_)
                | RoomOperation::Skill(_)
                | RoomOperation::Timer(RoomTimerOperation::Silence { .. }))
        ));
        assert!(shared.parse(tool, &args).is_err());
    }
    for args in [
        json!({"action":"archive","reason":"old"}),
        json!({"action":"archive","replaces_id":"../a","reason":"old"}),
        json!({"action":"archive","text":"overwrite","replaces_id":"a","reason":"old"}),
    ] {
        assert!(matches!(
            personal.parse("memory_propose", &args),
            Ok(RoomOperation::Invalid { .. })
        ));
    }
    let stale = json!({"state_key":"a","content":{"text":"old","rev":1}});
    let deleted = json!({"state_key":"a","content":{"deleted":true,"rev":2}});
    assert!(crate::room_memory::reduce(&[deleted, stale]).is_empty());
}
