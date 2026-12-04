//! Bidirectional conversion between ACP v1 `elicitation/create` requests and
//! Hagency's `crate::questions::{Question, Answers}` prompt model.
use super::schema::{CreateElicitationRequest, CreateElicitationResponse};
use crate::questions::{Answer, Answers, Question, QuestionOption};
use serde_json::Value;
use std::collections::BTreeMap;

/// Parse an ACP v1 `CreateElicitationRequest` into Hagency `Question` cards.
pub fn to_questions(req: &CreateElicitationRequest) -> Vec<Question> {
    if req.mode.as_deref() == Some("url") {
        let prompt = match &req.url {
            Some(url) if !url.is_empty() => format!("{} ({url})", req.message),
            _ => req.message.clone(),
        };
        return vec![Question {
            id: "confirm".to_owned(),
            header: "Action required".to_owned(),
            question: prompt,
            options: vec![
                QuestionOption {
                    label: "Continue".to_owned(),
                    description: "Accept and proceed".to_owned(),
                },
                QuestionOption {
                    label: "Decline".to_owned(),
                    description: "Decline this request".to_owned(),
                },
            ],
            other: false,
            secret: false,
            multi_select: false,
        }];
    }

    let Some(props) = req
        .requested_schema
        .as_ref()
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
    else {
        return vec![Question {
            id: "response".to_owned(),
            header: "Input".to_owned(),
            question: req.message.clone(),
            options: Vec::new(),
            other: true,
            secret: false,
            multi_select: false,
        }];
    };

    let mut out = Vec::new();
    for (key, prop) in props {
        let header = prop
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or(key.as_str())
            .to_owned();
        let prompt = prop
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                if props.len() == 1 {
                    req.message.clone()
                } else {
                    header.clone()
                }
            });
        let kind = prop.get("type").and_then(Value::as_str).unwrap_or("string");
        let mut options = Vec::new();
        let mut multi_select = false;

        if let Some(enum_vals) = prop.get("enum").and_then(Value::as_array) {
            let names = prop.get("enumNames").and_then(Value::as_array);
            for (idx, val) in enum_vals.iter().enumerate() {
                if let Some(s) = val.as_str() {
                    let desc = names
                        .and_then(|a| a.get(idx))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    options.push(QuestionOption {
                        label: s.to_owned(),
                        description: desc,
                    });
                }
            }
        } else if let Some(one_of) = prop.get("oneOf").and_then(Value::as_array) {
            for item in one_of {
                if let Some(s) = item.get("const").and_then(Value::as_str) {
                    let desc = item
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    options.push(QuestionOption {
                        label: s.to_owned(),
                        description: desc,
                    });
                }
            }
        } else if kind == "boolean" {
            options.push(QuestionOption {
                label: "true".to_owned(),
                description: "Yes".to_owned(),
            });
            options.push(QuestionOption {
                label: "false".to_owned(),
                description: "No".to_owned(),
            });
        } else if kind == "array" {
            multi_select = true;
            if let Some(items) = prop.get("items") {
                if let Some(enum_vals) = items.get("enum").and_then(Value::as_array) {
                    for val in enum_vals {
                        if let Some(s) = val.as_str() {
                            options.push(QuestionOption {
                                label: s.to_owned(),
                                description: String::new(),
                            });
                        }
                    }
                }
            }
        }

        let other = options.is_empty();
        out.push(Question {
            id: key.clone(),
            header,
            question: prompt,
            options,
            other,
            secret: prop.get("format").and_then(Value::as_str) == Some("password"),
            multi_select,
        });
    }
    if out.is_empty() {
        out.push(Question {
            id: "response".to_owned(),
            header: "Input".to_owned(),
            question: req.message.clone(),
            options: Vec::new(),
            other: true,
            secret: false,
            multi_select: false,
        });
    }
    out
}

/// Convert Hagency `Answers` back into an ACP v1 `CreateElicitationResponse`.
pub fn from_answers(
    req: &CreateElicitationRequest,
    answers: Option<&Answers>,
) -> CreateElicitationResponse {
    let Some(answers) = answers else {
        return CreateElicitationResponse::Cancel;
    };
    if answers.is_empty() {
        return CreateElicitationResponse::Decline;
    }
    if req.mode.as_deref() == Some("url") {
        let accepted = matches!(
            answers.get("confirm"),
            Some(Answer::Option(v)) if v.eq_ignore_ascii_case("continue")
        );
        return if accepted {
            CreateElicitationResponse::Accept { content: None }
        } else {
            CreateElicitationResponse::Decline
        };
    }

    let props = req
        .requested_schema
        .as_ref()
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object);

    let mut content = BTreeMap::new();
    for (id, answer) in answers {
        let prop_type = props
            .and_then(|p| p.get(id))
            .and_then(|p| p.get("type"))
            .and_then(Value::as_str);
        let value = match answer {
            Answer::Option(s) | Answer::Text(s) => coerce_scalar(s, prop_type),
            Answer::Options(list) => Value::Array(list.iter().cloned().map(Value::String).collect()),
        };
        content.insert(id.clone(), value);
    }
    CreateElicitationResponse::Accept {
        content: Some(content),
    }
}

fn coerce_scalar(raw: &str, prop_type: Option<&str>) -> Value {
    match prop_type {
        Some("boolean") => Value::Bool(matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "true" | "yes" | "1"
        )),
        Some("integer") => raw
            .trim()
            .parse::<i64>()
            .map(Value::from)
            .unwrap_or_else(|_| Value::String(raw.to_owned())),
        Some("number") => raw
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(raw.to_owned())),
        _ => Value::String(raw.to_owned()),
    }
}
