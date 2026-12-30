//! Schema 2 of org.octosense.article. The desktop tests this wire representation
//! against the actual editor parser without coupling the Cargo workspaces.
use serde_json::{json, Value};
use sha2::{Sha256, Digest};

pub fn thread(content: &mut Value, root: Option<&str>) {
    if let Some(root) = root {
        content["m.relates_to"] = json!({"rel_type":"m.thread","event_id":root,"is_falling_back":true,"m.in_reply_to":{"event_id":root}});
    }
}

pub fn notice(text: &str, root: Option<&str>, replace: Option<&str>) -> Value {
    let mut content = json!({"msgtype":"m.notice","body":text,"m.mentions":{}});
    if let Some(event) = replace {
        json!({"msgtype":"m.notice","body":format!("* {text}"),"m.mentions":{},
            "m.new_content":content,"m.relates_to":{"rel_type":"m.replace","event_id":event}})
    } else {
        thread(&mut content, root);
        content
    }
}

#[derive(Default)]
struct Blocks {
    items: Vec<Value>,
    plain: Vec<String>,
    paragraph: Vec<String>,
}
impl Blocks {
    fn push(&mut self, kind: &str, text: &str) {
        let index = self.items.len();
        self.items
            .push(json!({"id":format!("b{index}"),"kind":kind,"text":text}));
        let line = match kind {
            "bullet" => format!("• {text}"),
            "numbered" => format!("– {text}"),
            "divider" => "────────".to_owned(),
            "markdown" => text
                .lines()
                .skip(1)
                .take(text.lines().count().saturating_sub(2))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => text.to_owned(),
        };
        self.plain.push(line);
    }
    fn flush(&mut self) {
        if !self.paragraph.is_empty() {
            let text = self.paragraph.join("\n");
            self.paragraph.clear();
            self.push("paragraph", &text);
        }
    }
    fn parse(&mut self, input: &str) {
        let mut lines = input.lines();
        while let Some(line) = lines.next() {
            let t = line.trim();
            if t.starts_with("```") || t.starts_with("~~~") {
                self.flush();
                let marker = t.as_bytes()[0];
                let width = t.bytes().take_while(|c| *c == marker).count();
                let fence = &t[..width];
                let mut source = t.to_owned();
                for code in lines.by_ref() {
                    if code.trim().starts_with(fence) && code.trim().bytes().all(|c| c == marker) {
                        break;
                    }
                    source.push('\n');
                    source.push_str(code);
                }
                source.push('\n');
                source.push_str(fence);
                self.push("markdown", &source);
                continue;
            }
            let heading = t.trim_start_matches('#');
            let digits = t.trim_start_matches(|c: char| c.is_ascii_digit());
            let item = if t.is_empty() {
                self.flush();
                continue;
            } else if t.len() >= 3 && ['-', '*', '_'].iter().any(|c| t.chars().all(|v| v == *c)) {
                ("divider", "")
            } else if heading.starts_with(' ') && (1..=6).contains(&(t.len() - heading.len())) {
                (
                    if t.len() - heading.len() <= 2 {
                        "heading2"
                    } else {
                        "heading3"
                    },
                    heading.trim(),
                )
            } else if let Some(body) = t.strip_prefix('>') {
                ("quote", body.trim_start())
            } else if t.starts_with("- ") || t.starts_with("+ ") || t.starts_with("* ") {
                ("bullet", &t[2..])
            } else if digits.len() < t.len()
                && (digits.starts_with(". ") || digits.starts_with(") "))
            {
                ("numbered", &digits[2..])
            } else {
                self.paragraph.push(line.to_owned());
                continue;
            };
            self.flush();
            self.push(item.0, item.1);
        }
        self.flush();
    }
}

pub fn article_content(
    txn: &str,
    title: &str,
    summary: Option<&str>,
    markdown: &str,
    root: Option<&str>,
    encrypted: bool,
) -> Result<Value, Value> {
    let mut blocks = Blocks::default();
    let summary = summary.unwrap_or_default().trim();
    let title = title.trim();
    // The editor has additional character limits. Keep the complete text in
    // the article itself when an ASCII title or summary exceeds those limits.
    if title.chars().count() > 120 {
        blocks.push("heading2", title);
    }
    if summary.chars().count() > 240 {
        blocks.push("paragraph", summary);
    }
    blocks.parse(markdown);
    if blocks.items.len() > 8192
        || !blocks
            .items
            .iter()
            .any(|b| b["text"].as_str().is_some_and(|v| !v.trim().is_empty()))
    {
        return Err(
            json!({"error":"invalid_arguments","tool":"publish_room_article","reason":"Include article text and at most 8192 blocks"}),
        );
    }
    let id = format!("{:x}", Sha256::digest(txn.as_bytes()));
    let article = json!({"schema":2,"version":1,"assets":{},"document":{
        "schema":2,"id":id,"title":title.chars().take(120).collect::<String>(),"summary":summary.chars().take(240).collect::<String>(),
        "theme":"classic","author":"","compact":false,"large_type":false,"modified":0,"blocks":blocks.items
    }});
    let body = [title, summary, &blocks.plain.join("\n")]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut content =
        json!({"msgtype":"m.text","body":body,"m.mentions":{},"org.octosense.article":article});
    thread(&mut content, root);
    let bytes = content.to_string().len();
    let limit = if encrypted { 44 * 1024 } else { 55 * 1024 };
    let data = content["org.octosense.article"].to_string().len();
    if bytes > limit || data > 55000 {
        return Err(
            json!({"error":"article_too_large","bytes":bytes,"limit_bytes":limit,"article_bytes":data,"article_limit_bytes":55000,"reason":"Shorten the article or use send_file"}),
        );
    }
    Ok(content)
}

#[test]
fn notices_and_event_limits() {
    let first = notice("starting", Some("$root"), None);
    assert_eq!(first["m.relates_to"]["rel_type"], "m.thread");
    assert_eq!(first["m.relates_to"]["event_id"], "$root");
    let update = notice("ready", Some("$root"), Some("$first"));
    assert_eq!(update["m.relates_to"]["rel_type"], "m.replace");
    assert_eq!(update["m.relates_to"]["event_id"], "$first");
    assert!(update["m.new_content"].get("m.relates_to").is_none());
    let text = "a".repeat(23 * 1024);
    assert!(article_content("tx", "Title", None, &text, None, false).is_ok());
    assert_eq!(
        article_content("tx", "Title", None, &text, None, true).unwrap_err()["limit_bytes"],
        44 * 1024
    );
    assert_eq!(
        article_content("tx", "Title", None, &"a".repeat(48 * 1024), None, false).unwrap_err()["limit_bytes"],
        55 * 1024
    );
}
