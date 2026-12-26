use super::*;
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;

fn endpoint(provider: Provider, base: &str) -> Endpoint {
    Endpoint {
        provider,
        base_url: base.into(),
        model: "synthetic/model:small".into(),
    }
}

fn key(s: &str) -> Zeroizing<String> {
    Zeroizing::new(s.into())
}

#[test]
fn provider_defaults_and_wire_format() {
    for (provider, name, expected) in [
        (Provider::Openai, "openai", "https://api.openai.com/v1"),
        (
            Provider::Anthropic,
            "anthropic",
            "https://api.anthropic.com/v1",
        ),
        (
            Provider::Gemini,
            "gemini",
            "https://generativelanguage.googleapis.com/v1beta/openai",
        ),
        (Provider::Mistral, "mistral", "https://api.mistral.ai/v1"),
        (Provider::Xai, "xai", "https://api.x.ai/v1"),
        (Provider::Deepseek, "deepseek", "https://api.deepseek.com"),
        (Provider::Ollama, "ollama", "http://127.0.0.1:11434/v1"),
        (Provider::LmStudio, "lmStudio", "http://127.0.0.1:1234/v1"),
    ] {
        let parsed: Endpoint =
            serde_json::from_value(json!({"provider":name, "model":"example"})).unwrap();
        let normalized = parsed.validated().unwrap();
        assert_eq!(normalized.provider, provider);
        assert_eq!(normalized.base_url, expected);
        assert_eq!(normalized.local(), expected.starts_with("http:"));
        assert_eq!(
            serde_json::to_value(normalized).unwrap(),
            json!({"provider":name, "baseUrl":expected, "model":"example"})
        );
        assert_eq!(
            endpoint(provider, &format!("{expected}/"))
                .validated()
                .unwrap()
                .base_url,
            expected
        );
        assert_eq!(
            endpoint(provider, &format!("{expected}/models")).validated(),
            Err(Error::Invalid)
        );
        assert_eq!(
            endpoint(provider, "https://other.example").validated(),
            Err(Error::Invalid)
        );
    }
    assert_eq!(
        endpoint(Provider::Openai, "HTTPS://API.OPENAI.COM:443/")
            .validated()
            .unwrap()
            .base_url,
        "https://api.openai.com/v1"
    );
    assert_eq!(
        endpoint(Provider::Ollama, "http://localhost:11434")
            .validated()
            .unwrap()
            .base_url,
        "http://127.0.0.1:11434/v1"
    );
    assert!(
        endpoint(Provider::LmStudio, "http://localhost:11434")
            .validated()
            .is_err()
    );
    for (provider, name) in [
        (Provider::OpenaiCompatible, "openaiCompatible"),
        (Provider::AnthropicCompatible, "anthropicCompatible"),
    ] {
        assert_eq!(serde_json::to_value(provider).unwrap(), name);
        assert!(endpoint(provider, "").validated().is_err());
        assert!(endpoint(provider, "http://[::1]:4242/api/v1").local());
        assert!(!endpoint(provider, "https://localhost.example/api/v1").local());
        assert_eq!(
            endpoint(provider, "https://EXAMPLE.org:8443/prefix/v1/")
                .validated()
                .unwrap()
                .base_url,
            "https://example.org:8443/prefix/v1"
        );
    }
}

#[test]
fn ambiguous_urls_fail_before_binding() {
    for base in [
        "https://api.openai.com.example/v1",
        "https:api.openai.com://api.openai.com",
        "https://api.openai.com.:443",
        "https://api.openai.com:444/v1",
        "https://api.openai.com/v1beta",
        "https://api.openai.com/v1/../v1",
        "https://api.openai.com@other.example",
        "http://api.openai.com/v1",
    ] {
        assert!(
            endpoint(Provider::Openai, base).validated().is_err(),
            "{base}"
        );
    }
    for base in [
        "http://localhost.example",
        "http:localhost://localhost",
        "http://[::ffff:127.0.0.1]",
        "http://0.0.0.0",
        "http://192.168.1.5:11434",
        "http://127.1",
        "http://2130706433",
        "http://0x7f000001",
        "http://127.0.0.1:",
        "http://127.0.0.1:0",
        "http://localhost.",
        "file:///v1",
        "https:///example.org",
        "https://@example.org",
        "https://user:secret@example.org",
        "https://example.org?key",
        "https://example.org/#",
        "https://example.org/v1?",
        "https://example.org/v1/%2e%2e",
        "https://example.org/v1/.",
        "https://example.org/v1//",
        "https://example.org\\evil",
        "https://example.org//",
        "https://example.org/v1/chat/completions",
        "https://example.org/v1/MESSAGES/",
        "https://example.org/api/models/foo",
        "https://example.org/sk-test",
        "https://example.org/api_key/value",
        "https://example.org/\tv1",
        "https://example.org/v1/chat%2fcompletions",
        " https://example.org",
        "https://example.org/../v1",
    ] {
        let ep = endpoint(Provider::OpenaiCompatible, base);
        assert!(!ep.local(), "{base}");
        assert_eq!(ep.validated_for_discovery(), Err(Error::Invalid), "{base}");
    }
}

#[test]
fn model_ids_are_checked_before_discovery_and_inference() {
    let mut ep = endpoint(Provider::Ollama, "");
    ep.model.clear();
    assert!(ep.clone().validated_for_discovery().is_ok());
    assert_eq!(ep.clone().validated(), Err(Error::Invalid));
    for id in [
        "../model",
        "model/../other",
        "model//name",
        "model ",
        "a\nb",
        "model?key",
        "https://example.org",
        "tag:cloud",
        "demo:large-CLOUD",
        "demo-cloud:latest",
        &"x".repeat(257),
    ] {
        ep.model = id.into();
        assert_eq!(ep.clone().validated_for_discovery(), Err(Error::Invalid));
    }
    for id in [
        "a/b:0.5b",
        "ft:gpt-4o:team::id",
        "example/q4@q8_0",
        "foo-1.0",
    ] {
        ep.model = id.into();
        assert!(ep.clone().validated().is_ok());
    }
}

#[test]
fn provider_specific_payloads() {
    for provider in [
        Provider::Openai,
        Provider::Gemini,
        Provider::Mistral,
        Provider::Xai,
        Provider::Deepseek,
        Provider::Ollama,
        Provider::LmStudio,
        Provider::OpenaiCompatible,
    ] {
        let body = endpoint(provider, "").payload("policy", "input");
        assert_eq!(
            body["messages"],
            json!([{"role":"system","content":"policy"},{"role":"user","content":"input"}])
        );
        assert_eq!(body["stream"], false);
        assert_eq!(body["model"], "synthetic/model:small");
        assert_eq!(
            body.get("store"),
            matches!(provider, Provider::Openai | Provider::OpenaiCompatible)
                .then_some(&Value::Bool(false))
        );
        let cap = if provider == Provider::Openai {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        assert_eq!(body[cap], 4096);
        assert!(body.get("tools").is_none() && body.get("user").is_none());
    }
    for provider in [Provider::Anthropic, Provider::AnthropicCompatible] {
        let body = endpoint(provider, "").payload("policy", "input");
        assert_eq!(
            body,
            json!({"model":"synthetic/model:small","system":"policy","messages":[{"role":"user","content":"input"}],"stream":false,"max_tokens":4096})
        );
    }
}

fn chat() -> Value {
    json!({"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"reply"}}]})
}

fn messages() -> Value {
    json!({"type":"message","role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":"re"},{"type":"text","text":"ply"}]})
}

#[test]
fn require_a_complete_text_turn() {
    for (path, value) in [
        ("/choices/0/finish_reason", json!("length")),
        ("/choices/0/finish_reason", json!("tool_calls")),
        ("/choices/0/finish_reason", Value::Null),
        ("/choices/0/message/role", json!("user")),
        ("/choices/0/message/content", json!(" ")),
        ("/choices/0/message/content", json!([{"type":"tool_call"}])),
    ] {
        let mut response = chat();
        *response.pointer_mut(path).unwrap() = value;
        assert!(Provider::Openai.text(&response).is_err());
    }
    for field in ["tool_calls", "function_call", "refusal", "audio", "error"] {
        let mut response = chat();
        response["choices"][0]["message"][field] = json!([{"text":"synthetic"}]);
        assert!(Provider::Openai.text(&response).is_err());
    }
    let mut response = chat();
    response["choices"].as_array_mut().unwrap().push(json!({}));
    assert!(Provider::Openai.text(&response).is_err());
    for reason in [
        "max_tokens",
        "pause_turn",
        "tool_use",
        "refusal",
        "stop_sequence",
    ] {
        let mut response = messages();
        response["stop_reason"] = reason.into();
        assert!(Provider::Anthropic.text(&response).is_err());
    }
    for kind in ["tool_use", "server_tool_use", "thinking", "other"] {
        let mut response = messages();
        response["content"][1]["type"] = kind.into();
        assert!(Provider::Anthropic.text(&response).is_err());
    }
    for (provider, mut response) in [
        (Provider::Openai, chat()),
        (Provider::Anthropic, messages()),
    ] {
        response["error"] = json!({"message":"synthetic"});
        assert_eq!(provider.text(&response), Err(Error::Unavailable));
    }
}

#[test]
fn stop_reasons_do_not_override_partial_frames() {
    for (provider, mut reply, parts) in [
        (
            Provider::OpenaiCompatible,
            chat(),
            &["", "/choices/0", "/choices/0/message"],
        ),
        (
            Provider::AnthropicCompatible,
            messages(),
            &["", "/content/0", "/content/1"],
        ),
    ] {
        reply["status"] = "completed".into();
        reply["done"] = true.into();
        if !provider.anthropic() {
            reply["object"] = "chat.completion".into();
        }
        assert_eq!(provider.text(&reply).as_deref(), Ok("reply"));
        for path in parts {
            for (field, value) in [
                ("status", json!("incomplete")),
                ("incomplete_details", json!({"reason":"max_tokens"})),
                ("delta", json!({"text":"prefix"})),
                ("error", json!({"type":"overloaded_error"})),
                ("done", json!(false)),
                ("partial", json!(true)),
                ("incomplete", json!(true)),
                ("truncated", json!(true)),
                ("stream", json!(true)),
            ] {
                let mut partial = reply.clone();
                partial.pointer_mut(path).unwrap()[field] = value;
                assert_eq!(
                    provider.text(&partial),
                    Err(Error::Unavailable),
                    "{provider:?} {path} {field}"
                );
            }
        }
        for (field, value) in [
            ("object", "chat.completion.chunk"),
            ("type", "message_delta"),
        ] {
            let mut frame = reply.clone();
            frame[field] = value.into();
            assert_eq!(provider.text(&frame), Err(Error::Unavailable));
        }
    }
}

struct Captured {
    line: String,
    headers: String,
    body: Vec<u8>,
}

// An ephemeral loopback listener receives exactly one synthetic request. Close
// the listener after accept so following a redirect or retrying fails the test.
fn mock(
    provider: Provider,
    status: u16,
    response: Value,
    cancel_after_request: Option<Arc<AtomicBool>>,
) -> (Endpoint, thread::JoinHandle<Captured>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let ep = endpoint(provider, &base);
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        drop(listener);
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut headers = String::new();
        let mut len = 0;
        loop {
            let mut header = String::new();
            assert_ne!(reader.read_line(&mut header).unwrap(), 0);
            if header == "\r\n" {
                break;
            }
            let header = header.to_ascii_lowercase();
            if let Some(value) = header.strip_prefix("content-length:") {
                len = value.trim().parse().unwrap();
            }
            headers.push_str(&header);
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body).unwrap();
        if let Some(cancel) = cancel_after_request {
            cancel.store(true, Ordering::Relaxed);
        }
        let bytes = response.to_string();
        write!(
            stream,
            "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\n\
             Location: {base}/other\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}",
            bytes.len()
        )
        .unwrap();
        Captured {
            line,
            headers,
            body,
        }
    });
    (ep, handle)
}

#[test]
fn loopback_call_uses_only_the_selected_protocol() {
    for (provider, response, path) in [
        (Provider::OpenaiCompatible, chat(), "chat/completions"),
        (Provider::AnthropicCompatible, messages(), "messages"),
    ] {
        let (ep, server) = mock(provider, 200, response, None);
        let output = ep.call(
            key("synthetic-key"),
            "policy",
            "input",
            &AtomicBool::new(false),
        );
        assert_eq!(output.as_deref(), Ok("reply"));
        let req = server.join().unwrap();
        assert_eq!(req.line, format!("POST /v1/{path} HTTP/1.1\r\n"));
        assert!(req.headers.contains("content-type: application/json\r\n"));
        if provider.anthropic() {
            assert!(req.headers.contains("x-api-key: synthetic-key\r\n"));
            assert!(req.headers.contains("anthropic-version: 2023-06-01\r\n"));
            assert!(!req.headers.contains("authorization:"));
        } else {
            assert!(
                req.headers
                    .contains("authorization: bearer synthetic-key\r\n")
            );
            assert!(!req.headers.contains("x-api-key:"));
        }
        assert_eq!(
            serde_json::from_slice::<Value>(&req.body).unwrap(),
            ep.payload("policy", "input")
        );
    }
}

#[test]
fn discovery_is_prompt_free_and_filters_invalid_ids() {
    for (provider, suffix) in [
        (Provider::OpenaiCompatible, "models"),
        (Provider::AnthropicCompatible, "models?limit=1000"),
    ] {
        let (mut ep, server) = mock(
            provider,
            200,
            json!({"data":[{"id":"z"},{"id":"a"},{"id":"z"},{"id":"bad id"},{"id":"remote:cloud"}]}),
            None,
        );
        ep.model.clear();
        assert_eq!(
            ep.models(key(""), &AtomicBool::new(false)).unwrap(),
            ["a", "z"]
        );
        let req = server.join().unwrap();
        assert_eq!(req.line, format!("GET /v1/{suffix} HTTP/1.1\r\n"));
        assert!(req.body.is_empty());
        assert!(!req.headers.contains("authorization:") && !req.headers.contains("x-api-key:"));
    }
    let ep = endpoint(Provider::Anthropic, "");
    for body in [
        json!({"data":[],"has_more":true}),
        json!({"error":"bad","data":[]}),
        json!({"data":[{}]}),
    ] {
        assert_eq!(ep.model_ids(&body), Err(Error::Unavailable));
    }
}

#[test]
fn statuses_and_secrets_are_confined_to_the_transport() {
    for (status, expected) in [
        (206, Error::Unavailable),
        (307, Error::Denied),
        (400, Error::Invalid),
        (401, Error::Unauthorized),
        (403, Error::Denied),
        (429, Error::RateLimited),
        (503, Error::Unavailable),
    ] {
        let (ep, server) = mock(
            Provider::OpenaiCompatible,
            status,
            json!({"error":"synthetic-key and input"}),
            None,
        );
        let err = ep
            .call(
                key("synthetic-key"),
                "policy",
                "input",
                &AtomicBool::new(false),
            )
            .unwrap_err();
        assert_eq!(err, expected);
        assert!(!format!("{err:?} {err}").contains("synthetic-key"));
        server.join().unwrap();
    }
    let ep = endpoint(
        Provider::OpenaiCompatible,
        "https://synthetic-key@example.org",
    );
    assert!(!format!("{ep:?}").contains("synthetic-key"));
}

#[test]
fn cloud_auth_is_required_and_headers_are_sensitive() {
    for provider in [Provider::Anthropic, Provider::Openai] {
        let ep = endpoint(provider, "").validated().unwrap();
        assert_eq!(ep.auth_header(key("")), Err(Error::Unauthorized));
        let (_, header) = ep.auth_header(key("synthetic-key")).unwrap().unwrap();
        assert!(header.is_sensitive());
        assert!(!format!("{header:?}").contains("synthetic-key"));
    }
}

#[test]
fn no_send_for_cancelled_or_invalid_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let ep = endpoint(
        Provider::OpenaiCompatible,
        &format!("http://{}", listener.local_addr().unwrap()),
    );
    let cancel = AtomicBool::new(true);
    assert_eq!(
        ep.call(key(""), "", "input", &cancel),
        Err(Error::Cancelled)
    );
    assert_eq!(ep.models(key(""), &cancel), Err(Error::Cancelled));
    cancel.store(false, Ordering::Relaxed);
    assert_eq!(
        ep.call(key("bad\r\nheader"), "", "input", &cancel),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        ep.call(key(""), "", &"x".repeat(MAX_INPUT + 1), &cancel),
        Err(Error::Invalid)
    );
    assert_eq!(ep.call(key(""), "", " ", &cancel), Err(Error::Invalid));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(listener);
    assert_eq!(ep.models(key(""), &cancel), Err(Error::Offline));
}

#[test]
fn cancellation_during_send_discards_valid_response() {
    let cancel = Arc::new(AtomicBool::new(false));
    let (ep, server) = mock(
        Provider::OpenaiCompatible,
        200,
        chat(),
        Some(cancel.clone()),
    );
    assert_eq!(
        ep.call(key(""), "", "input", &cancel),
        Err(Error::Cancelled)
    );
    server.join().unwrap();
}

#[test]
fn reads_are_bounded_without_a_length_header() {
    let cancel = AtomicBool::new(false);
    let deadline = Instant::now() + CALL_TIMEOUT;
    let mut bytes = vec![b' '; MAX_RESPONSE];
    bytes[0..2].copy_from_slice(b"{}");
    assert_eq!(
        read_response(&bytes[..], None, deadline, &cancel),
        Ok(json!({}))
    );
    bytes.push(b' ');
    assert_eq!(
        read_response(&bytes[..], None, deadline, &cancel),
        Err(Error::Unavailable)
    );
    assert_eq!(
        read_response(&b"{}"[..], None, Instant::now(), &cancel),
        Err(Error::Unavailable)
    );
    assert_eq!(
        read_response(&b"{broken"[..], None, deadline, &cancel),
        Err(Error::Unavailable)
    );
}

#[test]
fn a_stream_or_byte_range_is_not_a_single_json_response() {
    let mut headers = HeaderMap::new();
    assert_eq!(check_headers(&headers), Ok(()));
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("Application/JSON; charset=utf-8"),
    );
    assert_eq!(check_headers(&headers), Ok(()));
    headers.insert(CONTENT_RANGE, HeaderValue::from_static("bytes 0-20/100"));
    assert_eq!(check_headers(&headers), Err(Error::Unavailable));
    headers.remove(CONTENT_RANGE);
    headers.append(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    assert_eq!(check_headers(&headers), Err(Error::Unavailable));
    for mime in [
        "text/event-stream; charset=utf-8",
        "application/x-ndjson",
        "application/json-seq",
    ] {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(mime));
        assert_eq!(check_headers(&headers), Err(Error::Unavailable));
    }
}

#[test]
fn a_complete_looking_prefix_still_requires_clean_eof() {
    let cancel = AtomicBool::new(false);
    let deadline = Instant::now() + CALL_TIMEOUT;
    for mut reply in [chat(), messages()] {
        reply["usage"] = json!({"tokens": 25, "other": [null, false, -1, 0.25]});
        let bytes = serde_json::to_vec(&reply).unwrap();
        let length = bytes.len() as u64;
        let (first, rest) = bytes.split_at(bytes.len() / 2);
        let fragmented = first.chain(rest);
        assert_eq!(
            read_response(fragmented, Some(length), deadline, &cancel),
            Ok(reply)
        );
        for mismatch in [length - 1, length + 1] {
            assert_eq!(
                read_response(&bytes[..], Some(mismatch), deadline, &cancel),
                Err(Error::Unavailable)
            );
        }
        for suffix in ["\n{}", "\ndata: [DONE]\n\n", "\n{\"error\":"] {
            let stream = bytes.as_slice().chain(suffix.as_bytes());
            assert_eq!(
                read_response(stream, None, deadline, &cancel),
                Err(Error::Unavailable)
            );
        }
    }
}

#[test]
fn duplicate_fields_cannot_hide_a_truncated_turn() {
    let cancel = AtomicBool::new(false);
    let deadline = Instant::now() + CALL_TIMEOUT;
    for raw in [
        r#"{"choices":[{"finish_reason":"length","finish_reason":"stop","message":{"role":"assistant","content":"prefix"}}]}"#,
        r#"{"type":"message","role":"assistant","stop_reason":"max_tokens","stop_reas\u006fn":"end_turn","content":[{"type":"text","text":"prefix"}]}"#,
        r#"{"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"prefix","error":{},"error":null}}]}"#,
    ] {
        assert_eq!(
            read_response(raw.as_bytes(), None, deadline, &cancel),
            Err(Error::Unavailable)
        );
    }
}

#[test]
fn cancellation_or_read_error_after_valid_json_discards_the_draft() {
    struct LastRead<'a> {
        cancel: &'a AtomicBool,
        cancelled: bool,
        dropped: bool,
    }
    impl Read for LastRead<'_> {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            self.cancel.store(self.cancelled, Ordering::Relaxed);
            if self.dropped {
                Err(std::io::ErrorKind::ConnectionReset.into())
            } else {
                Ok(0)
            }
        }
    }
    let cancel = AtomicBool::new(false);
    let expired = LastRead {
        cancel: &cancel,
        cancelled: true,
        dropped: false,
    };
    assert_eq!(
        read_response(expired, None, Instant::now(), &cancel),
        Err(Error::Unavailable)
    );
    assert!(!cancel.load(Ordering::Relaxed));

    for (cancelled, dropped, expected) in [
        (false, true, Error::Unavailable),
        (true, true, Error::Cancelled),
        (true, false, Error::Cancelled),
    ] {
        let cancel = AtomicBool::new(false);
        let bytes = chat().to_string();
        let stream = bytes.as_bytes().chain(LastRead {
            cancel: &cancel,
            cancelled,
            dropped,
        });
        assert_eq!(
            read_response(stream, None, Instant::now() + CALL_TIMEOUT, &cancel),
            Err(expected)
        );
    }
}
