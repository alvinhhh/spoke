//! The MCP side. Each tool call makes one short connection to the app, so a session that only
//! connects or checks its servers never touches an approval.
use crate::{
    ipc::{Endpoint, Stream},
    wire::{self, Request},
};
use spoke_ai::mcp::{self, Call, MAX_TEXT, Outcome};
use std::{
    io::{BufRead, Write},
    time::{Duration, Instant},
};

/// Longest wait for the app, which may be busy with its mailbox.
const WAIT: Duration = Duration::from_secs(10);

const NOT_OPEN: &str = "No conversation is approved in Spoke right now. Ask the user to open the \
conversation in Spoke and approve it, then try again.";
const NO_ANSWER: &str = "Spoke gave no answer, so this call may not have worked. The approval may \
have ended. Ask the user to check Spoke before trying again.";

/// Answer an MCP client until `input` ends.
pub fn connect(input: impl BufRead, output: impl Write) -> spoke_ai::Result<()> {
    let endpoint = Endpoint::default();
    mcp::run(input, output, |call| deliver(&endpoint, call))
}

fn deliver(endpoint: &Endpoint, call: Call) -> Outcome {
    let request = match call {
        Call::Read { code } => Request::Read { code },
        Call::Return { handoff: None, .. } => {
            return Err("Pass the handoff ID that read_approved_context returned.".into());
        }
        Call::Return { body, .. } if body.chars().count() > MAX_TEXT => {
            return Err(format!(
                "The draft is too long. Send up to {MAX_TEXT} characters."
            ));
        }
        Call::Return {
            handoff: Some(handoff),
            body,
        } => Request::Return { handoff, body },
    };
    let until = Instant::now() + WAIT;
    let stream = Stream::connect(endpoint, until).map_err(|_| NOT_OPEN)?;
    wire::send(&stream, &request, until)
        .and_then(|()| wire::receive(&stream, until))
        .unwrap_or_else(|_| Err(NO_ANSWER.into()))
}
