//! The conversation: what the model was told and what it answered, kept
//! in `/work/.flare` between turns, and turned into an OpenAI-compatible
//! chat request.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Why the model stopped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    /// It finished.
    Stop,
    /// It hit the output limit: its tool calls may be cut short.
    Length,
    /// It asked for tools.
    ToolUse,
    /// The provider said it failed.
    Error(String),
}

/// A tool call the model asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Its id, which the result names.
    pub id: String,
    /// The tool.
    pub name: String,
    /// Its arguments, JSON as the model wrote them.
    pub arguments: String,
}

/// What the model answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assistant {
    /// Its text.
    pub text: String,
    /// Its reasoning, if the provider sent it apart. Kept in the
    /// transcript; not sent back to the model.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    /// The tools it asked for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<ToolCall>,
    /// Why it stopped.
    pub stop: Stop,
}

/// One message of the conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Message {
    /// What the agent is told it is.
    System {
        /// The text.
        text: String,
    },
    /// A task, from Jarmo.
    User {
        /// The text.
        text: String,
    },
    /// The model's answer.
    Assistant(Assistant),
    /// What a tool call came to.
    Tool {
        /// The call it answers.
        call_id: String,
        /// The tool.
        name: String,
        /// Its result.
        text: String,
        /// Whether it failed.
        is_error: bool,
    },
}

impl Message {
    /// The message as an OpenAI-compatible chat request carries it.
    pub fn openai(&self) -> Value {
        match self {
            Self::System { text } => json!({ "role": "system", "content": text }),
            Self::User { text } => json!({ "role": "user", "content": text }),
            Self::Assistant(answer) => {
                let mut message = json!({
                    "role": "assistant",
                    "content": if answer.text.is_empty() && !answer.calls.is_empty() { Value::Null } else { Value::String(answer.text.clone()) },
                });
                if !answer.calls.is_empty() {
                    message["tool_calls"] = Value::Array(
                        answer
                            .calls
                            .iter()
                            .map(|call| {
                                json!({
                                    "id": call.id,
                                    "type": "function",
                                    "function": { "name": call.name, "arguments": call.arguments },
                                })
                            })
                            .collect(),
                    );
                }
                message
            }
            Self::Tool { call_id, text, .. } => {
                json!({ "role": "tool", "tool_call_id": call_id, "content": text })
            }
        }
    }

    /// Its size, roughly, in bytes: for keeping a request small.
    pub fn size(&self) -> usize {
        match self {
            Self::System { text } | Self::User { text } => text.len(),
            Self::Assistant(answer) => {
                answer.text.len()
                    + answer
                        .calls
                        .iter()
                        .map(|call| call.arguments.len() + call.name.len())
                        .sum::<usize>()
            }
            Self::Tool { text, .. } => text.len(),
        }
    }
}

/// The messages a request carries: the system message, then the newest
/// messages that fit in `budget` bytes, starting at a task (a tool result
/// without its call would be refused by a provider).
pub fn window(system: &Message, history: &[Message], budget: usize) -> Vec<Message> {
    let mut start = history.len();
    let mut used = 0;
    for (index, message) in history.iter().enumerate().rev() {
        used += message.size();
        if used > budget {
            break;
        }
        start = index;
    }
    let mut messages = history[start..]
        .iter()
        .position(|message| matches!(message, Message::User { .. }))
        .map_or_else(
            || within_active_task(history, budget),
            |offset| history[start + offset..].to_vec(),
        );
    reduce(&mut messages, budget);
    std::iter::once(system.clone()).chain(messages).collect()
}

/// Complete selectable units: a task is one, and an answer is kept with the
/// results of its calls. Orphan results are not made into a new unit.
fn groups(history: &[Message]) -> Vec<std::ops::Range<usize>> {
    let mut groups = Vec::new();
    let mut index = 0;
    while index < history.len() {
        let mut end = index + 1;
        match &history[index] {
            Message::Assistant(answer) => {
                for call in &answer.calls {
                    if matches!(history.get(end), Some(Message::Tool { call_id, .. }) if call_id == &call.id)
                    {
                        end += 1;
                    } else {
                        break;
                    }
                }
                if end != index + 1 + answer.calls.len() {
                    index = end;
                    continue;
                }
            }
            Message::Tool { .. } => {
                index += 1;
                continue;
            }
            _ => {}
        }
        groups.push(index..end);
        index = end;
    }
    groups
}

fn collect(history: &[Message], mut selected: Vec<std::ops::Range<usize>>) -> Vec<Message> {
    selected.sort_by_key(|range| range.start);
    selected
        .into_iter()
        .flat_map(|range| history[range].iter().cloned())
        .collect()
}

/// If the byte cutoff is inside the active task, carry its task and newest
/// complete answer groups rather than starting with an orphaned result.
fn within_active_task(history: &[Message], budget: usize) -> Vec<Message> {
    let active = history
        .iter()
        .rposition(|message| matches!(message, Message::User { .. }));
    let mut selected = Vec::new();
    let mut used = 0;
    if let Some(active) = active {
        selected.push(active..active + 1);
        used = history[active].size();
    }
    let after_active = active.map_or(0, |index| index + 1);
    for (answers, range) in groups(history)
        .into_iter()
        .rev()
        .filter(|range| range.start >= after_active)
        .enumerate()
    {
        let size = history[range.clone()]
            .iter()
            .map(Message::size)
            .sum::<usize>();
        if answers > 0 && used + size > budget {
            break;
        }
        used += size;
        selected.push(range);
    }
    collect(history, selected)
}

/// Keep both ends and state exactly how many original bytes were removed.
/// UTF-8 boundaries move inward so neither retained end cuts a character.
fn shortened(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let marker = format!("[truncated {} bytes]", text.len());
    let retained = limit.saturating_sub(marker.len());
    let mut head = retained / 2;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - (retained - retained / 2);
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    let removed = tail - head;
    format!(
        "{}[truncated {removed} bytes]{}",
        &text[..head],
        &text[tail..]
    )
}

/// Reduce the oldest tool results first, and the active user task only when
/// shrinking those results cannot make the selected groups fit.
fn reduce(messages: &mut [Message], budget: usize) {
    let mut used = messages.iter().map(Message::size).sum::<usize>();
    for message in messages.iter_mut() {
        if used <= budget {
            break;
        }
        if let Message::Tool { text, .. } = message {
            let old = text.len();
            let shortened = shortened(text, old.saturating_sub(used - budget));
            used = used - old + shortened.len();
            *text = shortened;
        }
    }
    if used > budget
        && let Some(Message::User { text }) = messages
            .iter_mut()
            .rev()
            .find(|message| matches!(message, Message::User { .. }))
    {
        let old = text.len();
        let shortened = shortened(text, old.saturating_sub(used - budget));
        *text = shortened;
    }
}

/// At most `keep` messages for persistence, cut at a task boundary where
/// possible and otherwise at complete answer/result boundaries in the active
/// task. The active task is not discarded to reach the numeric limit.
pub fn tail(history: &[Message], keep: usize) -> Vec<Message> {
    if keep == 0 {
        return Vec::new();
    }
    if history.len() <= keep {
        return history.to_vec();
    }
    let from = history.len() - keep;
    if let Some(offset) = history[from..]
        .iter()
        .position(|message| matches!(message, Message::User { .. }))
    {
        return history[from + offset..].to_vec();
    }
    let active = history
        .iter()
        .rposition(|message| matches!(message, Message::User { .. }));
    let capacity = active.map_or(keep, |_| keep - 1);
    let after_active = active.map_or(0, |index| index + 1);
    let mut selected = Vec::new();
    let mut used = 0;
    for range in groups(history)
        .into_iter()
        .rev()
        .filter(|range| range.start >= after_active)
    {
        if used + range.len() > capacity {
            break;
        }
        used += range.len();
        selected.push(range);
    }
    if let Some(active) = active {
        selected.push(active..active + 1);
    }
    collect(history, selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_and_results_read_as_openai_writes_them() {
        let answer = Message::Assistant(Assistant {
            text: String::new(),
            reasoning: "hm".into(),
            calls: vec![ToolCall {
                id: "c1".into(),
                name: "read".into(),
                arguments: "{\"path\":\"a\"}".into(),
            }],
            stop: Stop::ToolUse,
        });
        assert_eq!(
            answer.openai(),
            json!({ "role": "assistant", "content": null, "tool_calls": [
                { "id": "c1", "type": "function", "function": { "name": "read", "arguments": "{\"path\":\"a\"}" } }
            ]})
        );
        let result = Message::Tool {
            call_id: "c1".into(),
            name: "read".into(),
            text: "x".into(),
            is_error: false,
        };
        assert_eq!(
            result.openai(),
            json!({ "role": "tool", "tool_call_id": "c1", "content": "x" })
        );
        let back: Message = serde_json::from_value(serde_json::to_value(&answer).unwrap()).unwrap();
        assert_eq!(back, answer);
    }

    fn assert_pairs(messages: &[Message]) {
        let mut expected = std::collections::VecDeque::new();
        for message in messages {
            match message {
                Message::System { .. } | Message::User { .. } => {
                    assert!(expected.is_empty(), "a task has unmatched tool results");
                }
                Message::Assistant(answer) => {
                    assert!(expected.is_empty(), "an answer interrupts tool results");
                    expected.extend(answer.calls.iter().map(|call| call.id.clone()));
                }
                Message::Tool { call_id, .. } => {
                    assert_eq!(expected.pop_front().as_deref(), Some(call_id.as_str()));
                }
            }
        }
    }

    #[test]
    fn the_window_keeps_the_newest_from_a_task() {
        let system = Message::System { text: "s".into() };
        let user = |t: &str| Message::User { text: t.into() };
        let tool = |t: &str| Message::Tool {
            call_id: "c".into(),
            name: "bash".into(),
            text: t.into(),
            is_error: false,
        };
        let history = vec![
            user("old task"),
            tool(&"x".repeat(100)),
            user("new"),
            tool("ok"),
        ];
        let window = window(&system, &history, 50);
        assert_eq!(window, vec![system.clone(), user("new"), tool("ok")]);
        assert_eq!(super::window(&system, &history, 10_000).len(), 5);
    }

    #[test]
    fn an_oversized_active_task_is_visibly_truncated_not_dropped() {
        let system = Message::System { text: "s".into() };
        let original = format!("start {} end", "x".repeat(300));
        let history = vec![Message::User { text: original }];
        let selected = window(&system, &history, 96);
        assert_eq!(selected.len(), 2, "the active task is always retained");
        assert_eq!(selected[0], system);
        let Message::User { text } = &selected[1] else {
            panic!("the active task changed role");
        };
        assert!(text.starts_with("start "), "{text}");
        assert!(text.ends_with(" end"), "{text}");
        assert!(text.contains("[truncated "), "{text}");
        assert!(selected[1].size() <= 96, "{text}");
    }

    #[test]
    fn tool_results_shrink_oldest_first_inside_a_complete_call_group() {
        let system = Message::System { text: "s".into() };
        let first = format!("begin-{}-end", "a".repeat(208));
        let second = format!("begin-{}-end", "b".repeat(208));
        let history = vec![
            Message::User {
                text: "current".into(),
            },
            Message::Assistant(Assistant {
                text: String::new(),
                reasoning: String::new(),
                calls: vec![
                    ToolCall {
                        id: "c1".into(),
                        name: "read".into(),
                        arguments: "{}".into(),
                    },
                    ToolCall {
                        id: "c2".into(),
                        name: "read".into(),
                        arguments: "{}".into(),
                    },
                ],
                stop: Stop::ToolUse,
            }),
            Message::Tool {
                call_id: "c1".into(),
                name: "read".into(),
                text: first,
                is_error: false,
            },
            Message::Tool {
                call_id: "c2".into(),
                name: "read".into(),
                text: second.clone(),
                is_error: false,
            },
        ];
        let selected = window(&system, &history, 300);
        assert_eq!(selected.len(), 5, "the whole active group is retained");
        assert_pairs(&selected);
        let Message::Tool { text: oldest, .. } = &selected[3] else {
            panic!("the first result changed role");
        };
        assert!(oldest.starts_with("begin-"), "{oldest}");
        assert!(oldest.ends_with("-end"), "{oldest}");
        assert!(oldest.contains("[truncated "), "{oldest}");
        assert!(
            matches!(&selected[4], Message::Tool { text, .. } if text == &second),
            "the newer result is reduced only after the oldest one"
        );
        assert_eq!(
            selected.iter().skip(1).map(Message::size).sum::<usize>(),
            300
        );
    }
}
