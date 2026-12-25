# Local Codex

Spoke does not offer an installed Codex. `spoke_ai::codex::availability()` returns `available: false` with the reasons, and no setting overrides it. The transport in `crates/codex-adapter` is complete and tested against a stand-in, but it has no public entry while the route is off. It has never run a real Codex.

Checked on 24 December 2026 against the official documentation and the source of Codex 0.180.0.

## Why it is off

| Spoke requires | What Codex app-server offers |
|---|---|
| The account and who pays, confirmed before mail is sent | With a ChatGPT plan token, `account/read` answers `account: null`. Spoke can check the token it passes in, but Codex confirms neither the account nor the billing. |
| No personal settings, instructions or history | A saved Codex sign-in lives beside all of them, and app-server cannot ignore the user's configuration. OpenAI also says app-server sign-in "has never been permitted for commercial or hosted services" and recommends Sign in with ChatGPT. |
| No tools, files, MCP or shell | `isolatedDynamicTools` does this, but it is experimental, missing from the published schema, and ignored by versions before 0.179.0. A read-only sandbox alone still allows reads and commands. |
| No other processes | App-server does not report processes it starts itself. |

## What to offer instead

Offer the direct ChatGPT plan route in `crates/plan` as a separate choice with its own consent. Never switch to it automatically. It is limited to sample data for now, so no ChatGPT route handles real mail today.

Plan errors stop the request, and OpenAI does not move it to another billing path. Usage past the plan's limits can still draw on credits if the user allowed that in [ChatGPT usage settings](https://chatgpt.com/settings/usage). An app has no documented way to read that setting, so say so before asking for consent.

## What the transport does

1. Accepts the absolute path of a native program. Scripts are refused, including the one npm installs. No shell is involved.
2. Checks the plan token's issuer, account, app, audience, permissions and dates. API keys are refused. The signature is not checked, so pass only tokens received from OpenAI.
3. Starts Codex in a new private directory with six environment variables and nothing inherited. The token is one of them, as OpenAI's setup requires.
4. Confirms the home directory, account answer, managed rules, settings, provider, model, service tier and isolation. The approved text is sent only after all of them pass.
5. Allows text and reasoning. A tool, approval, hook, model change or unknown message ends the request.
6. Returns text only from a completed turn, then kills the process group and deletes the directory. Cancellation, time limits and errors end the same way. Nothing is retried.

The token may be readable by other programs of the same user while Codex runs. Codex may write parts of a request to the private directory, and a crash of Spoke can leave that behind.

## Interfaces

| Item | Purpose |
|---|---|
| `spoke_ai::codex::availability()` | `Availability { available, blockers, reason, instead }` for settings |
| `Program::new(&Path)` | The Codex program the user chose |
| `Grant::new(token, &PlanAccount, now)` | Plan access for one confirmed account |
| `Request::new(grant, model, text)` | One approved request, usable once, up to 128 KiB |
| `Adapter::new(program, Limits)` | Time limits, by default 30 seconds to start and 120 to reply |
| `Adapter::run(&settings, account_id, request, &cancel)` | `NotEnabled` unless the mailbox chose Codex, then `Unavailable` while anything blocks |

Errors never contain text from Codex.

## Before switching it on

- OpenAI documents a stable isolation switch, and an answer that names the account and who pays.
- Codex processes are contained by the system. Windows needs a job object and is refused until then, as are phones.
- The program's publisher is checked.
- On Linux, 0.180.0 warns when it cannot find `bwrap`, and the adapter refuses any warning at startup.
- A test with a real Codex and synthetic text, with the account holder's consent.

## Tests

```sh
cargo test -p spoke-codex-adapter
cargo test -p spoke-ai codex
```

The process tests start their own program as a stand-in. They use no installed Codex, credential or network.

## Sources

- [Codex app-server with a ChatGPT plan](https://developers.openai.com/siwc/token-sharing-open-source/codex-app-server), [errors](https://developers.openai.com/siwc/token-sharing-open-source/errors-and-recovery), [models](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference) and [preview limits](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations)
- [App-server protocol and sign-in](https://developers.openai.com/codex/app-server)
- [App-server source and isolation notes, 0.180.0](https://github.com/openai/codex/tree/rust-v0.180.0/codex-rs/app-server)
