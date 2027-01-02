use super::*;
use serde_json::json;

struct Chunks(std::vec::IntoIter<Vec<u8>>);

impl Body for Chunks {
    fn chunk(&mut self) -> std::result::Result<Option<Vec<u8>>, TransportError> {
        Ok(self.0.next())
    }
}

const CAP: usize = 256;

/// Read `bytes` in pieces of `size`. Returns the reply and the text shown.
fn run(bytes: &[u8], size: usize) -> (Result<String>, String) {
    let chunks: Vec<_> = bytes.chunks(size).map(<[u8]>::to_vec).collect();
    let mut shown = String::new();
    let result = read(
        Box::new(Chunks(chunks.into_iter())),
        Some("text/event-stream"),
        None,
        "model-a",
        CAP,
        &mut |event| {
            if let Event::Text { delta } = event {
                shown.push_str(&delta);
            }
        },
    );
    (result.map(|done| done.text), shown)
}

fn stream(events: &[Value]) -> Vec<u8> {
    let lines: String = events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect();
    lines.into_bytes()
}

fn created() -> Value {
    json!({"type": "response.created", "response": {"id": "r", "model": "model-a", "status": "in_progress"}})
}

fn message(phase: &str, text: &str) -> Value {
    json!({"type": "message", "role": "assistant", "phase": phase,
           "content": [{"type": "output_text", "text": text}]})
}

fn added(at: u64, phase: &str) -> Value {
    json!({"type": "response.output_item.added", "output_index": at,
           "item": {"type": "message", "role": "assistant", "phase": phase, "content": []}})
}

fn delta(at: u64, text: &str) -> Value {
    json!({"type": "response.output_text.delta", "output_index": at, "content_index": 0, "delta": text})
}

fn completed(output: Value) -> Value {
    json!({"type": "response.completed", "response": {"id": "r", "model": "model-a", "status": "completed", "output": output}})
}

#[test]
fn a_matching_model_is_required_by_completion() {
    let early =
        json!({"type": "response.created", "response": {"id": "r", "status": "in_progress"}});
    let end = json!({"type": "response.completed", "response": {"id": "r", "status": "completed", "output": []}});
    let mut mismatch = completed(json!([]));
    mismatch["response"]["model"] = json!("model-b");

    for (first, last, accepted) in [
        (early.clone(), end.clone(), false),
        (early.clone(), completed(json!([])), true),
        (created(), end, true),
        (early, mismatch.clone(), false),
        (created(), mismatch, false),
    ] {
        let events = [first, added(0, "final_answer"), delta(0, "preview"), last];
        let (result, shown) = run(&stream(&events), 7);
        assert_eq!(shown, "preview");
        if accepted {
            assert_eq!(result.unwrap(), "preview");
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Protocol);
            assert_eq!(error.reason(), Some("served_model"));
        }
    }
}

#[test]
fn every_reported_model_must_match_the_request() {
    let reply = |first: Value, last: Value| {
        let mut start = created();
        start["response"]["model"] = first;
        let mut end = completed(json!([message("", "OK")]));
        end["response"]["model"] = last;
        run(&stream(&[start, end]), 7).0
    };
    let slug = json!("model-a");
    let dated = json!("model-a-2024-02-29");
    for (first, last) in [
        (slug.clone(), slug.clone()),
        (slug.clone(), dated.clone()),
        (dated.clone(), slug.clone()),
    ] {
        assert_eq!(reply(first, last).unwrap(), "OK");
    }
    for wrong in [
        json!("model-b"),
        json!("model-a-mini"),
        json!("model-a-2025-02-29"),
        json!("model-a-2026-12-01-extra"),
        json!("model-a bad"),
        json!(null),
        json!(42),
    ] {
        for error in [
            reply(wrong.clone(), slug.clone()).unwrap_err(),
            reply(slug.clone(), wrong).unwrap_err(),
        ] {
            assert_eq!(error.kind(), ErrorKind::Protocol);
            assert_eq!(error.reason(), Some("served_model"));
        }
    }
    assert!(reply(dated, json!("model-a-2026-12-01")).is_err());
}

#[test]
fn decoding_does_not_depend_on_how_bytes_arrive() {
    // Text that imitates the wire format must stay text.
    let text = "a\n\nevent: response.completed\ndata: {\"type\":\"response.completed\"}\n\né🙂";
    let events = [
        created(),
        added(0, ""),
        delta(0, text),
        completed(json!([])),
    ];
    let mut bytes = b"\xEF\xBB\xBF: comment\r\n\r\n".to_vec();
    for (at, event) in events.iter().enumerate() {
        // Every allowed line ending, unused fields, and data on two lines.
        let end = ["\n", "\r\n", "\r"][at % 3];
        let event = event.to_string().replacen(',', &format!(",{end}data:"), 1);
        bytes.extend(
            format!("id: {at}{end}retry: 5{end}datax: 1{end}data: {event}{end}{end}").bytes(),
        );
    }
    for size in (1..=48).chain([bytes.len()]) {
        let (result, shown) = run(&bytes, size);
        assert_eq!(result.unwrap(), text, "pieces of {size}");
        assert_eq!(shown, text);
    }
}

#[test]
fn malformed_streams_are_refused() {
    let data = |text: &[u8]| [b"data: ", text, b"\n\n"].concat();
    let half = [
        b"data: ".as_slice(),
        &vec![b'x'; MAX_EVENT_BYTES / 2],
        b"\n",
    ]
    .concat();
    for (reason, bytes) in [
        ("event_encoding", data(b"\"\xFF\"")),
        ("event_json", data(b"{\"type\":")),
        ("event_type", data(b"{}")),
        ("event_type", data(b"[1]")),
        ("response_id", data(br#"{"type":"response.created"}"#)),
        (
            "output_index",
            data(br#"{"type":"response.output_text.delta","delta":"x"}"#),
        ),
        ("event_size", vec![b'x'; MAX_EVENT_BYTES + 1]),
        ("event_size", half.repeat(2)),
    ] {
        let error = run(&bytes, 64 * 1024).0.unwrap_err();
        assert_eq!(
            (error.kind(), error.reason()),
            (ErrorKind::Protocol, Some(reason))
        );
    }
}

#[test]
fn the_finished_response_decides_the_text() {
    let note = message("commentary", "working note");
    for (output, expected) in [
        // Some responses finish without repeating the text.
        (json!([]), "streamed"),
        (json!([note]), "streamed"),
        (json!([message("final_answer", "final")]), "final"),
        (
            json!([{"type": "reasoning", "summary": []}, note, message("", "one"), message("", "two")]),
            "one\n\ntwo",
        ),
    ] {
        let events = [
            created(),
            added(0, "commentary"),
            delta(0, "working note"),
            added(1, "final_answer"),
            delta(1, "streamed"),
            completed(output),
        ];
        let (result, shown) = run(&stream(&events), 100);
        assert_eq!(result.unwrap(), expected);
        assert_eq!(shown, "streamed", "working notes are never shown");
    }
    let events = [created(), completed(json!([{"type": "function_call"}]))];
    let error = run(&stream(&events), 100).0.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnexpectedOutput);
}

#[test]
fn hidden_characters_are_removed() {
    let text = "a\u{202E}b\u{2066}c\0d\u{1b}[1me\u{E0041}f\r\n\tg";
    let events = [
        created(),
        added(0, ""),
        delta(0, text),
        completed(json!([message("", text)])),
    ];
    let (result, shown) = run(&stream(&events), 100);
    assert_eq!(result.unwrap(), "abcd[1mef\n\tg");
    assert_eq!(shown, "abcd[1mef\n\tg");
}

#[test]
fn every_way_to_grow_the_text_is_capped() {
    let long = "x".repeat(CAP + 1);
    for last in [
        delta(0, &long),
        json!({"type": "response.output_text.done", "output_index": 0, "content_index": 0, "text": long}),
        json!({"type": "response.output_item.done", "output_index": 0, "item": message("", &long)}),
        completed(json!([message("", &long)])),
    ] {
        let error = run(&stream(&[created(), added(0, ""), last]), 100)
            .0
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::OutputTooLarge);
    }
}

#[test]
fn new_informational_events_are_ignored() {
    let events = [
        json!({"type": "response.queued", "response": {"id": "r"}}),
        created(),
        json!({"type": "response.reasoning_summary_text.delta", "delta": "private"}),
        json!({"type": "response.some_future_event", "text": "private"}),
        added(0, ""),
        delta(0, "answer"),
        completed(json!([])),
    ];
    let (result, shown) = run(&stream(&events), 100);
    assert_eq!(
        (result.unwrap().as_str(), shown.as_str()),
        ("answer", "answer")
    );
}

#[test]
fn failures_inside_the_stream_keep_their_code() {
    let failed = |code: &str| json!({"type": "response.failed", "response": {"id": "r", "error": {"code": code, "message": "prose"}}});
    for (event, kind, code) in [
        (
            json!({"type": "error", "code": "rate_limit_exceeded", "message": "prose"}),
            ErrorKind::RateLimited,
            "rate_limit_exceeded",
        ),
        (
            json!({"type": "error", "error": {"code": "server_error"}}),
            ErrorKind::TemporarilyUnavailable,
            "server_error",
        ),
        (
            failed("invalid_prompt"),
            ErrorKind::Refused,
            "invalid_prompt",
        ),
        (
            failed("something_new"),
            ErrorKind::Interrupted,
            "something_new",
        ),
    ] {
        let error = run(&stream(&[created(), event]), 100).0.unwrap_err();
        assert_eq!(error.kind(), kind);
        assert_eq!(error.http().unwrap().code.as_deref(), Some(code));
    }
}

#[test]
fn a_json_terminal_event_must_pass_the_same_checks_as_streamed_output() {
    let attempt = |bytes: &[u8]| {
        let chunks = bytes.chunks(4096).map(<[u8]>::to_vec).collect::<Vec<_>>();
        read(
            Box::new(Chunks(chunks.into_iter())),
            Some("application/json"),
            None,
            "model-a",
            CAP,
            &mut |_| panic!("a single JSON object has no provisional text"),
        )
        .map(|done| done.text)
    };
    let good = completed(json!([message("final_answer", "hello")]));
    assert_eq!(
        attempt(&serde_json::to_vec(&good).unwrap()).unwrap(),
        "hello"
    );
    let mut direct = good["response"].clone();
    direct["object"] = json!("response");
    assert_eq!(
        attempt(&serde_json::to_vec(&direct).unwrap()).unwrap(),
        "hello"
    );
    for (key, value) in [
        ("model", json!("wrong-model")),
        ("object", json!("not-a-response")),
        ("status", json!("failed")),
        ("tools", json!([{"type": "web_search"}])),
        ("type", json!("response.created")),
    ] {
        let mut invalid = direct.clone();
        invalid[key] = value;
        assert!(
            attempt(&serde_json::to_vec(&invalid).unwrap()).is_err(),
            "{key}"
        );
    }
    for mut event in [good.clone(), created()] {
        event["response"]["model"] = json!("wrong-model");
        assert_eq!(
            attempt(&serde_json::to_vec(&event).unwrap())
                .unwrap_err()
                .kind(),
            ErrorKind::Protocol
        );
    }
    let mut too_big = good;
    too_big["extra"] = json!("x".repeat(MAX_EVENT_BYTES));
    assert_eq!(
        attempt(&serde_json::to_vec(&too_big).unwrap())
            .unwrap_err()
            .kind(),
        ErrorKind::Protocol
    );
}
