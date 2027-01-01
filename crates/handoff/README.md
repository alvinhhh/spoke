# Claude Code handoff

Lends one approved conversation to a Claude Code session the user runs themselves, and brings back
proposed text for review. Spoke never starts Claude Code, signs in to it or sees its credentials.

Each mailbox requires consent and each reply requires approval. Gmail also requires
confirmation that the session excludes mail from training. See [setup and app commands](../../docs/handoff-api.md).

## Flow

1. The user turns on the connector for one account (`Route::ClaudeCode`) and adds the connector to
   Claude Code once, with the command from `setup_command`. Show the command. Never run it for them
   or change Claude Code's settings. Use a dedicated empty folder and disable other tools.
2. In a reply, they choose to hand it off. The app shows the sender, recipients and exact excerpts.
3. They accept, and `Host::approve` opens the approval. It lasts five minutes, can be read once and
   takes one draft.
4. They copy the request into their own session. For connected mail, `read_approved_context`
   requires the `code` from that request. Missing or incorrect codes cannot read the mail.
   Test conversations use no code. Bundle the version 2 connector with the matching engine.
5. The draft appears next to theirs. They use it, edit it or drop it. Nothing is sent.

## Wiring

```rust
struct Records(Weak<Engine>);

impl App for Records {
    fn live(&self, target: &Target) -> Option<Live> {
        // Lock the engine and load the saved settings, account, sender, thread and draft.
    }
    fn changed(&self) {
        // Ask the UI to refresh `status`.
    }
}

let host = Host::new(Records(Arc::downgrade(&engine)));

let preview = host.preview(&live, None)?;      // Save the draft first.
let status = host.approve(preview.id, &live)?; // `live` read again when the user accepts.

if host.status().phase == Phase::Proposed {
    let proposal = host.take();                // Show it beside the draft. Never apply it for them.
}
proposal.check(&live)?;                        // When they accept `proposal.text`, before the edit.
```

- `App` methods run on the host's own thread with no host lock held. `Host` methods never call
  `App`, so you can call them while the engine is locked. `approve` can wait up to a second for the
  previous approval to close.
- While an approval is open, any change to the account, sending address, thread or draft ends it.
  That includes an autosave, so save the draft before the preview. Once a draft is back, the
  subject, attachments and schedule may change.
- `Preview`, `Status` and `Proposal` serialize to camelCase JSON. `Proposal` has the fields of the
  engine's other suggestions: `text` is the whole body, `message` only the new part.
- `changed` can fire without a visible change. An app without callbacks can poll `status` while its
  phase is `waiting` or `read`.
- On macOS, hold a `ProcessInfo` activity while an approval is open. App Nap could otherwise delay
  the answer past the connector's ten seconds.
- Bundle and sign the program with the app: `cargo build --release -p spoke-handoff --bin
  spoke-handoff`. A sandboxed macOS build needs an app group, because a sandboxed app and a terminal
  do not share a temporary folder.

## What the approval must say

Next to the account, sending address, recipients, text and the counts of what was left out:

- Claude Code gets this text once and sends it to the AI provider of that session, usually Anthropic.
  That account's terms and data settings apply.
- It counts toward that session's own plan or API usage. Spoke can't see or limit it.
- Claude Code keeps a readable copy on this computer, by default for 30 days.
- You can stop until it is read. After that the text can't be taken back.
- To disconnect, turn Claude Code off for the account, and run `claude mcp remove spoke`.

Refer to Claude Code in plain text only. Its name and logo may not name or brand a feature.

## What is shared

Text that the account owner or a recipient of the reply wrote, if everyone in To has already seen
it, and so has everyone in Cc who is part of the thread. Authors appear as "account owner" and
"recipient 1", identified by their From address alone.

Never shared: other people's messages, the user's unsent draft, spam, trash, attachments, message
IDs, headers, quoted history and the account's signature. Links are cut to their host and addresses
are replaced. Lines that look like credentials are left out, but that only knows English words and
common formats. The preview is the real safeguard.

Characters a reader can't see are removed in both directions, so they can't carry instructions in or
data out. That also removes the joiners some scripts and emoji use, and flattens indentation.

## Protection and its limits

- The session can read the approved text and return one draft. There is no tool to search, send, open
  a file or run a command, and nothing it passes can select other mail.
- Both sides check through the OS that the other runs as the same user. The channel exists only while
  an approval is open. No password or key is stored, logged or passed on a command line. The ID that
  ties a draft to its approval is worthless once that approval ends.
- The host reads current records again before it shares text and before it accepts a draft.
- Programs running as the same OS user can impersonate the app or observe the clipboard. The
  random code binds a read to one approval. Treat it as private. Spoke cannot verify which
  Claude Code session receives it or erase that session's [history](https://code.claude.com/docs/en/data-usage).
- **The session's other tools are out of Spoke's hands.** An email can still try to instruct the AI.
  The text is marked as untrusted, and Claude Code's own permissions apply.

The connector runs on desktop only. Phones and tablets have no channel.

## Try it

`cargo run -p spoke-handoff --example simulated_host` plays the app with a made-up conversation.
