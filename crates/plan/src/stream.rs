//! Server-sent events, and the rules for turning them into text.
//!
//! Text is provisional until `response.completed`. Anything that is not
//! assistant text ends the request.

use crate::{
    Error, ErrorKind, Result, TokenUsage,
    error::{HttpDetail, api_error},
    transport::{Body, TransportError},
};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// Largest single event. The final event repeats the whole response.
const MAX_EVENT_BYTES: usize = 1024 * 1024;

/// Progress reported while a request runs.
///
/// Discard everything shown so far if the call returns an error.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Event {
    /// The service accepted the request.
    Started,
    /// More provisional text.
    Text {
        /// Text to append to the preview.
        delta: String,
    },
}

impl std::fmt::Debug for Event {
    // Generated text stays out of logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Started => f.write_str("Started"),
            Self::Text { delta } => write!(f, "Text({} bytes)", delta.len()),
        }
    }
}

/// Splits bytes into event data, following the server-sent events format.
#[derive(Default)]
struct Decoder {
    line: Vec<u8>,
    data: Vec<u8>,
    has_data: bool,
    after_cr: bool,
    past_first_line: bool,
}

impl Decoder {
    fn push(&mut self, chunk: &[u8], events: &mut Vec<String>) -> Result<()> {
        for &byte in chunk {
            if std::mem::take(&mut self.after_cr) && byte == b'\n' {
                continue;
            }
            match byte {
                b'\n' | b'\r' => {
                    self.after_cr = byte == b'\r';
                    self.end_line(events)?;
                }
                _ if self.line.len() >= MAX_EVENT_BYTES => return Err(protocol("event_size")),
                _ => self.line.push(byte),
            }
        }
        Ok(())
    }

    fn end_line(&mut self, events: &mut Vec<String>) -> Result<()> {
        let line = std::mem::take(&mut self.line);
        let mut line = line.as_slice();
        if !std::mem::replace(&mut self.past_first_line, true) {
            line = line.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(line);
        }
        if line.is_empty() {
            let mut data = std::mem::take(&mut self.data);
            if std::mem::take(&mut self.has_data) {
                data.pop();
                events.push(String::from_utf8(data).map_err(|_| protocol("event_encoding"))?);
            }
            return Ok(());
        }
        // The event name is ignored: the JSON `type` is authoritative.
        let Some(value) = line.strip_prefix(b"data") else {
            return Ok(());
        };
        let value = match value.strip_prefix(b":") {
            Some(value) => value.strip_prefix(b" ").unwrap_or(value),
            None if value.is_empty() => value,
            None => return Ok(()),
        };
        if self.data.len() + value.len() >= MAX_EVENT_BYTES {
            return Err(protocol("event_size"));
        }
        self.data.extend_from_slice(value);
        self.data.push(b'\n');
        self.has_data = true;
        Ok(())
    }
}

fn protocol(reason: &'static str) -> Error {
    Error::because(ErrorKind::Protocol, reason)
}

fn unexpected(reason: &'static str) -> Error {
    Error::because(ErrorKind::UnexpectedOutput, reason)
}

#[derive(Default)]
struct Item {
    message: bool,
    /// Working notes some models send before the answer.
    commentary: bool,
    parts: BTreeMap<u64, String>,
}

pub(crate) struct Completed {
    pub(crate) text: String,
    pub(crate) served_model: Option<String>,
    pub(crate) tokens: Option<TokenUsage>,
}

enum Step {
    Quiet,
    Started,
    Text(String),
    Done(Completed),
}

/// A floating slug may resolve to a snapshot named `<slug>-YYYY-MM-DD`.
fn snapshot_base(model: &str) -> Option<&str> {
    let (base, date) = model.split_at_checked(model.len().checked_sub(11)?)?;
    if !date.bytes().enumerate().all(|(i, b)| match i {
        0 | 5 | 8 => b == b'-',
        _ => b.is_ascii_digit(),
    }) {
        return None;
    }
    let year = date[1..5].parse::<u16>().ok()?;
    let month = date[6..8].parse::<u8>().ok()?;
    let day = date[9..].parse::<u8>().ok()?;
    let days = match month {
        2 if year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    (year > 0 && (1..=days).contains(&day)).then_some(base)
}

/// Builds the reply from events.
struct Assembly<'a> {
    cap: usize,
    request_id: Option<String>,
    response_id: Option<String>,
    requested_model: &'a str,
    served_model: Option<String>,
    items: BTreeMap<u64, Item>,
}

impl Assembly<'_> {
    fn event(&mut self, event: &Value) -> Result<Step> {
        let kind = event["type"]
            .as_str()
            .ok_or_else(|| protocol("event_type"))?;
        match kind {
            "response.created" => {
                let first = self.response_id.is_none();
                self.envelope(&event["response"])?;
                if first {
                    return Ok(Step::Started);
                }
            }
            "response.in_progress" | "response.queued" => self.envelope(&event["response"])?,
            "response.output_item.added" => self.item(event, false)?,
            "response.output_item.done" => self.item(event, true)?,
            "response.content_part.added" | "response.content_part.done" => {
                match event["part"]["type"].as_str() {
                    Some("refusal") => return Err(Error::new(ErrorKind::Refused)),
                    Some("output_text" | "reasoning_text" | "summary_text") => {}
                    _ => return Err(unexpected("content_part")),
                }
            }
            "response.output_text.delta" => {
                let delta = event["delta"].as_str().ok_or_else(|| protocol("delta"))?;
                let item = self.message(event)?;
                let commentary = item.commentary;
                item.parts
                    .entry(index(event, "content_index")?)
                    .or_default()
                    .push_str(delta);
                self.check_size()?;
                let delta = clean(delta);
                if !commentary && !delta.is_empty() {
                    return Ok(Step::Text(delta));
                }
            }
            "response.output_text.done" => {
                if let Some(text) = event["text"].as_str() {
                    let part = index(event, "content_index")?;
                    self.message(event)?.parts.insert(part, text.to_owned());
                    self.check_size()?;
                }
            }
            "response.refusal.delta" | "response.refusal.done" => {
                return Err(Error::new(ErrorKind::Refused));
            }
            "response.completed" => return self.complete(&event["response"]).map(Step::Done),
            "response.incomplete" => {
                return Err(
                    match event["response"]["incomplete_details"]["reason"].as_str() {
                        Some("content_filter") => {
                            Error::because(ErrorKind::Refused, "content_filter")
                        }
                        Some("max_output_tokens") => {
                            Error::because(ErrorKind::Incomplete, "max_output_tokens")
                        }
                        _ => Error::new(ErrorKind::Incomplete),
                    },
                );
            }
            "response.failed" => return Err(self.failure(&event["response"]["error"])),
            // Top-level errors put the fields on the event itself.
            "error" if event["error"].is_object() => return Err(self.failure(&event["error"])),
            "error" => return Err(self.failure(event)),
            // Covers function, tool, search, shell, computer, and MCP calls.
            _ if kind.contains("_call") || kind.contains("mcp") || kind.contains(".audio") => {
                return Err(unexpected("tool_event"));
            }
            // New informational events must not break a request.
            _ => {}
        }
        Ok(Step::Quiet)
    }

    fn failure(&self, error: &Value) -> Error {
        api_error(HttpDetail::in_stream(
            error["code"].as_str(),
            error["param"].as_str(),
            self.request_id.clone(),
        ))
    }

    /// Check that every envelope describes the request that was sent.
    fn envelope(&mut self, response: &Value) -> Result<()> {
        let id = response["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| protocol("response_id"))?;
        if *self.response_id.get_or_insert_with(|| id.to_owned()) != id {
            return Err(protocol("response_id"));
        }
        if let Some(value) = response.get("model") {
            let model = value
                .as_str()
                .filter(|s| crate::session::is_slug(s))
                .ok_or_else(|| protocol("served_model"))?;
            // The service can echo the alias and its resolution in either
            // order, but it cannot change snapshots during one response.
            if model != self.requested_model {
                if snapshot_base(model) != Some(self.requested_model)
                    || snapshot_base(self.requested_model).is_some()
                    || self
                        .served_model
                        .as_deref()
                        .is_some_and(|prior| prior != self.requested_model && prior != model)
                {
                    return Err(protocol("served_model"));
                }
                self.served_model = Some(model.to_owned());
            } else if self.served_model.is_none() {
                self.served_model = Some(model.to_owned());
            }
        }
        if response["store"] == true {
            return Err(protocol("stored"));
        }
        if response["tools"].as_array().is_some_and(|t| !t.is_empty()) {
            return Err(unexpected("tools"));
        }
        Ok(())
    }

    fn item(&mut self, event: &Value, done: bool) -> Result<()> {
        let at = index(event, "output_index")?;
        let item = read_item(&event["item"])?;
        let known = self.items.entry(at).or_default();
        known.message = item.message;
        known.commentary = item.commentary;
        // The finished item is authoritative when it repeats the text.
        if done && item.parts.values().any(|text| !text.is_empty()) {
            known.parts = item.parts;
        }
        self.check_size()
    }

    fn message(&mut self, event: &Value) -> Result<&mut Item> {
        let at = index(event, "output_index")?;
        self.items
            .get_mut(&at)
            .filter(|item| item.message)
            .ok_or_else(|| protocol("output_index"))
    }

    fn check_size(&self) -> Result<()> {
        let size: usize = self
            .items
            .values()
            .flat_map(|item| item.parts.values())
            .map(String::len)
            .sum();
        if size > self.cap {
            return Err(Error::new(ErrorKind::OutputTooLarge));
        }
        Ok(())
    }

    fn complete(&mut self, response: &Value) -> Result<Completed> {
        self.envelope(response)?;
        if response["status"].as_str() != Some("completed") {
            return Err(protocol("status"));
        }
        // The model may first appear on any envelope, including this one.
        if self.served_model.is_none() {
            return Err(protocol("served_model"));
        }
        if let Some(output) = response["output"].as_array() {
            let mut items = BTreeMap::new();
            for (at, item) in (0u64..).zip(output) {
                items.insert(at, read_item(item)?);
            }
            // Some responses finish with an empty `output`, so keep the
            // streamed items unless this list has text of its own.
            if !answer(&items).trim().is_empty() {
                self.items = items;
                self.check_size()?;
            }
        }
        let text = clean(&answer(&self.items)).trim().to_owned();
        if text.is_empty() {
            return Err(Error::because(ErrorKind::Incomplete, "empty"));
        }
        let usage = &response["usage"];
        Ok(Completed {
            text,
            served_model: self.served_model.take(),
            tokens: usage["input_tokens"]
                .as_u64()
                .zip(usage["output_tokens"].as_u64())
                .map(|(input_tokens, output_tokens)| TokenUsage {
                    input_tokens,
                    output_tokens,
                }),
        })
    }
}

fn index(event: &Value, name: &'static str) -> Result<u64> {
    event[name].as_u64().ok_or_else(|| protocol(name))
}

fn read_item(item: &Value) -> Result<Item> {
    let mut found = Item::default();
    match item["type"].as_str() {
        Some("message") => found.message = true,
        Some("reasoning") => return Ok(found),
        _ => return Err(unexpected("output_item")),
    }
    if item["role"]
        .as_str()
        .is_some_and(|role| role != "assistant")
    {
        return Err(unexpected("role"));
    }
    found.commentary = item["phase"] == "commentary";
    for (at, part) in (0u64..).zip(item["content"].as_array().into_iter().flatten()) {
        match (part["type"].as_str(), part["text"].as_str()) {
            (Some("output_text"), Some(text)) => {
                found.parts.insert(at, text.to_owned());
            }
            (Some("refusal"), _) => return Err(Error::new(ErrorKind::Refused)),
            _ => return Err(unexpected("content_part")),
        }
    }
    Ok(found)
}

/// Join answer messages, leaving out working notes.
fn answer(items: &BTreeMap<u64, Item>) -> String {
    let messages: Vec<String> = items
        .values()
        .filter(|item| item.message && !item.commentary)
        .map(|item| item.parts.values().map(String::as_str).collect::<String>())
        .filter(|text| !text.trim().is_empty())
        .collect();
    messages.join("\n\n")
}

/// Remove characters that could make displayed text differ from its content:
/// control codes, marks that reorder text, and invisible "tag" letters.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| match c {
            '\n' | '\t' => true,
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{E0000}'..='\u{E007F}' => false,
            c => !c.is_control(),
        })
        .collect()
}

fn next_chunk(body: &mut dyn Body) -> Result<Option<Vec<u8>>> {
    body.chunk().map_err(|error| match error {
        TransportError::Interrupted => Error::new(ErrorKind::Interrupted),
        other => other.into(),
    })
}

enum First {
    Events(Vec<u8>),
    Json(Value),
}

/// Some responses are relayed with a generic MIME type. Inspect just the
/// first field before streaming. Never retry or accept arbitrary text as a
/// successful model test. A JSON error can still explain what the user needs.
fn first_chunk(body: &mut dyn Body, media_type: Option<&str>) -> Result<First> {
    let label = media_type
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim();
    match label.to_ascii_lowercase().as_str() {
        "text/event-stream" => return Ok(First::Events(Vec::new())),
        "" | "text/plain" | "application/json" | "application/octet-stream" => {}
        _ => return Err(protocol("content_type")),
    }
    let mut prefix = Vec::new();
    const BOM: &[u8] = b"\xef\xbb\xbf";
    const FIELDS: &[&[u8]] = &[b"data:", b"event:", b":", b"id:", b"retry:"];
    while prefix.len() < 1024 {
        let bytes = next_chunk(body)?.ok_or_else(|| protocol("content_type"))?;
        if prefix.is_empty() {
            prefix = bytes;
        } else {
            prefix.extend_from_slice(&bytes);
        }
        if BOM.starts_with(&prefix) {
            continue;
        }
        let start = prefix
            .strip_prefix(BOM)
            .unwrap_or(&prefix)
            .trim_ascii_start();
        let offset = prefix.len() - start.len();
        if offset >= 1024 {
            break;
        }
        if FIELDS.iter().any(|field| start.starts_with(field)) {
            prefix.drain(..offset);
            return Ok(First::Events(prefix));
        }
        if start.starts_with(b"{") {
            let mut data = zeroize::Zeroizing::new(prefix);
            while data.len() <= MAX_EVENT_BYTES {
                let Some(chunk) = next_chunk(body)? else {
                    return serde_json::from_slice(&data[offset..])
                        .map(First::Json)
                        .map_err(|_| protocol("content_type"));
                };
                if chunk.len() > MAX_EVENT_BYTES - data.len() {
                    break;
                }
                data.extend_from_slice(&chunk);
            }
            return Err(protocol("event_size"));
        }
        if !FIELDS.iter().any(|field| field.starts_with(start)) {
            return Err(protocol("content_type"));
        }
    }
    Err(protocol("content_type"))
}

/// Read a stream until the model finishes.
pub(crate) fn read(
    mut body: Box<dyn Body>,
    media_type: Option<&str>,
    request_id: Option<String>,
    requested_model: &str,
    cap: usize,
    on_event: &mut dyn FnMut(Event),
) -> Result<Completed> {
    let mut decoder = Decoder::default();
    let mut assembly = Assembly {
        cap,
        request_id,
        response_id: None,
        requested_model,
        served_model: None,
        items: BTreeMap::new(),
    };
    let mut chunk = match first_chunk(body.as_mut(), media_type)? {
        First::Events(bytes) => bytes,
        First::Json(event) => {
            if event["error"].is_object() {
                return Err(assembly.failure(&event["error"]));
            }
            // A non-streaming Responses envelope has no event wrapper.
            // It still needs the same status, model, tool and text checks.
            if event["object"] == "response" && event.get("type").is_none() {
                return assembly.complete(&event);
            }
            return match assembly.event(&event)? {
                Step::Done(done) => Ok(done),
                _ => Err(protocol("content_type")),
            };
        }
    };
    loop {
        let mut events = Vec::new();
        decoder.push(&chunk, &mut events)?;
        for event in events {
            if event == "[DONE]" {
                return Err(Error::new(ErrorKind::Interrupted));
            }
            let event = serde_json::from_str(&event).map_err(|_| protocol("event_json"))?;
            match assembly.event(&event)? {
                Step::Quiet => {}
                Step::Started => on_event(Event::Started),
                Step::Text(delta) => on_event(Event::Text { delta }),
                Step::Done(completed) => return Ok(completed),
            }
        }
        chunk = next_chunk(body.as_mut())?.ok_or_else(|| Error::new(ErrorKind::Interrupted))?;
    }
}

#[cfg(test)]
mod tests;
