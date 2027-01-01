# ChatGPT plan interface

Open a draft in a Gmail, Outlook, IMAP or POP3 mailbox. On Mac, choose **Writing tools → Ask ChatGPT**. On Windows, choose **Ask ChatGPT** from the composer’s More menu or the command palette.

Sign in, grant plan access and test a model in ChatGPT settings. The test uses the fixed text shown there. Test once per session. For each suggestion, check the text, model and account, then approve sharing and plan use. You can edit the result or discard it. Sending mail is a separate action.

Spoke connects directly to OpenAI. This option uses your ChatGPT plan, including credits if enabled. It never switches to an API key. Each mailbox has its own connection. For Gmail in source builds, [turn off training](endpoints.md#gmail) and confirm that choice for each request. Version 1.0.2 supports local writing only for Gmail.

The op exists on macOS, Windows and Linux. Linux answers `unavailable`, because Spoke has no protected credential store there. iOS and Android have no such op. The separate [mobile browser test](mobile-authorization.md) checks local redirects without requesting a grant.

## What the plan grant covers

Checked 29 December 2026 against the [open-source plan flow](https://developers.openai.com/siwc/token-sharing-open-source) and [usage controls](https://help.openai.com/en/articles/20001542-using-your-chatgpt-plan-in-other-apps-and-sites).

- Sign-in and permission to use a plan are separate. Check the returned scope before making a request. A connection without the usage grant cannot run a model.
- Both the content-free model check and drafting use plan allowance or permitted credits. Personal credit use depends on the user’s setting. Business credit use depends on workspace permissions. The local request counter measures neither tokens nor remaining credit.
- The [request requirements](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations) specify streaming with `store: false`. OpenAI may retain service logs. Check the [privacy policy](https://openai.com/policies/privacy-policy/), [personal data controls](https://openai.com/consumer-privacy/) or [business data terms](https://openai.com/enterprise-privacy/) for the account you connect.
- The [sign-in terms](https://openai.com/policies/sign-in-with-chatgpt-terms/) require express permission for background use. Spoke does not use the plan for automatic pre-drafting. Spoke shows the [privacy notice](privacy.md) before sign-in. Keep children’s personal information out of requests.

## Drafts

The [composer](endpoints.md#chatgpt-plan) handles draft text and approval. Use `chatgpt` for sign-in, model checks and account controls. The `preview`, `approve` and `poll` actions of `chatgpt` only accept the built-in examples in a test mailbox. Rust rejects these actions for a connected mailbox.

## Account commands

Every request is `{"op":"chatgpt","accountId":…,"action":…}` with the fields below. `?` marks optional fields.

| action | Fields | Can wait for | Effect |
|---|---|---|---|
| status | | OS credential store, first time only | Reads the current state. |
| unlock | | OS credential store, network | Tries again after `locked`. Finishes an interrupted sign-out or deletion. |
| connect | enablePlan?:Bool | OS credential store, network | Returns `signIn.url`. The rest runs in the background. |
| cancel | id | | Stops a sign-in or draft. For a finished one, dismisses it. |
| models | | network | Lists models. Uses none of the plan. |
| verify | model, consent:Bool | network, up to 3 minutes | Sends one fixed test request. Uses the plan. |
| setUsage | paused:Bool, maxRequests:Int (1–100) | | Saves Spoke's own limits. The count restarts with the app. |
| resumeUsage | | | Allows requests again after a limit. Only when the user asks. |
| preview | thread, goal, model | | Prepares the exact text to approve. Sends nothing. |
| approve | previewId | | Sends that text once. Works once, for five minutes. |
| poll | id, cursor?:Int | | Draft progress. |
| disconnect | | network, see below | Revokes the session and erases its tokens. Keeps the registration, so signing in again doesn't add a second app in ChatGPT. |
| forget | | network, see below | Does the same and deletes the whole record. |

`disconnect` and `forget` normally take a second or two, and give up on OpenAI after about 10 seconds. If a token renewal is already running on a dead network, they wait up to a minute for it, so that the newest token is the one revoked.

`poll` returns a Draft. Everything else returns the whole State, so replace your copy each time.

- **State** is {accountId, status, unavailable?:{reason, pending:String[]}, identity?:{label, tag, email?, emailVerified:Bool, name?}, signIn?:{id, phase, url?, expiresAt?:Long, showPlanWelcome:Bool, error?:Failure}, models?:{slug, name, verified:Bool, servedModel?}[], usage?:Usage, preview?:Preview, draft?:Draft, revocation?, error?:Failure}
- **Usage** is {state, waitUntil?:Long, paused:Bool, maxRequests:Int, requestsStarted:Int, lastRequest?:Tokens, manageUrl}
- **Preview** is {id, expiresAt:Long, thread, goal, model, destination, instructions, input, cost:{billing, requests:Int, requestsLeft:Int, inputCharacters:Int, summary}}
- **Draft** is {id, phase, thread, goal, model, delta, cursor:Int, more:Bool, text?, tokens?:Tokens, error?:Failure}
- **Tokens** is {inputTokens:Long, outputTokens:Long}
- **Failure** is {kind, recovery, message, retryAfterSeconds?:Int, reason?, code?, requestId?}

| Field | Values |
|---|---|
| status | unavailable, notConnected, locked, unreadable, signedOut, planAccessMissing, ready |
| unavailable.reason | localOnly (older engines), unsupportedPlatform |
| signIn.phase | starting, waiting, completed, failed, cancelled |
| draft.phase | running, completed, failed, cancelled |
| usage.state | ready, paused, capReached, limitReached, notEligible, waitUntil |
| thread | venueBooking, invoiceQuestion, hostileRequest |
| goal | accept, decline, askForDetails |
| revocation | confirmed, notNeeded, unconfirmed |

A ChatGPT problem is a normal reply with `error` set. A failed reply keeps the usual codes: `denied` for `verify` without consent, `invalid` for a bad field or cursor, `unavailable` for a draft that isn't there, plus `wrongAccount` and `cancelled`.

## Signing in

1. Call `connect`. Check that `signIn.url` is https on `auth.openai.com`, then open it in the system browser. Only this reply contains it. It can hold an ID token, so never log or keep it.
2. While `signIn.phase` is `waiting`, poll `status` about every 500 ms and offer Cancel. The page works until `expiresAt`.
3. On `completed`, read `status`. `planAccessMissing` means the user signed in but didn't allow plan use. Offer `connect` with `enablePlan:true`.
4. If `showPlanWelcome` is true, show "You're using your ChatGPT plan" with a "Got it" button, once per `signIn.id`.

Calling `connect` again replaces a sign-in that is still waiting. Signing in again only accepts the same ChatGPT account and workspace. To switch, `forget` first. This also clears the registration kept in memory for retrying an unfinished sign-in.

## Checking a model

Being listed doesn't prove access, so a model has to pass `verify` before it can be used. First tell the user that this sends one short test message with none of their mail, and that it counts toward their plan. Send `consent:true` only from the button that agrees to that. A check lasts until Spoke restarts, the user signs in again, or the provider withdraws or changes that model.

The response must identify the requested model or a dated version of it. Drafts must report the same version that passed the test. A missing or changed model discards the result, clears pending previews for that model and returns `chooseModel`. A new test requires another tap. Spoke never switches models automatically.

## Built-in examples

1. Call `preview`. Show all of `identity`, `model`, `destination`, `instructions`, `input` and `cost.summary`. A new preview replaces the last one.
2. Call `approve` from the button that accepts exactly that text. `draft.id` names the request.
3. Call `poll` about every 150 ms, starting without a cursor and passing back the `cursor` you got. Append `delta`, and poll again at once if `more`. Mark the text as unfinished and don't let the user edit it yet.
4. On `completed`, replace everything shown with `text`. It is plain text for the user to edit. Nothing is applied or sent for them.
5. On `failed` or `cancelled`, clear the unfinished text. The approval is spent, so a retry starts with a new preview.

A refusal that Spoke can predict (paused, over a limit, or another request running) leaves the approval usable.

## Next steps after an error

Show `message`. It is fixed text from Spoke, never text from a server. `recovery` says what to offer:

| recovery | Offer |
|---|---|
| none | Nothing. The user stopped it. |
| retry | The same action again, after `retryAfterSeconds` if set. |
| unlock | `unlock`, once the device's credential store is available. |
| forget | `forget`. The saved record is damaged, and nothing else can use it. |
| signIn | `connect`. |
| enablePlanUsage | `connect` with `enablePlan:true`. |
| manageUsage | `usage.manageUrl` in the browser, then `resumeUsage` when the user says they changed something. |
| adjustControls | `setUsage`. |
| chooseModel | `models`, then `verify`. |
| reviewAgain | `preview`. |
| explain | Only the message. Trying again won't help. |
| report | A bug report with `kind`, `reason`, `code` and `requestId`. |

On `locked`, always offer `unlock`. `status` keeps reporting `locked` without asking the OS again, so polling never repeats a password prompt.

When `revocation` is `unconfirmed`, say that the sign-in is gone from this device but OpenAI didn't confirm it. Point to the connected apps in ChatGPT's settings.

## What OpenAI asks the interface to show

These come from its [interface guidelines](https://developers.openai.com/siwc/ui-ux-guidelines):

- A "Continue with ChatGPT" button in their branding, wherever this page says `connect`.
- "Using ChatGPT plan" and a "Manage usage" link to `usage.manageUrl` near the draft.
- "Manage usage" as the main action on `limitReached`. Never switch to another way of paying without asking.

## Rules for native code

- Store nothing. Tokens never cross this interface.
- Call nothing here at launch. Wait until the user opens ChatGPT settings or chooses Ask ChatGPT.
- Run anything that can wait away from the serial read and write lanes. `spoke_cancel` stops `connect`, `models` and `verify`. It also cuts short the wait for OpenAI in `disconnect` and `forget`, which still erase the tokens.
- The `remove` op signs out of ChatGPT first, so for a connected mailbox it can take as long as `forget`. `spoke_cancel` doesn't shorten that.
- With App Sandbox, the sign-in callback needs the network client and server entitlements.

## What is stored

| Where | What |
|---|---|
| OS credential store | One record per connection: tokens, the registration and the verified identity. Also one random ID for this installation. |
| Encrypted mailbox | The name of that record, an unfinished sign-out or deletion, and the user's limits. |
| Memory only | Models, checks, previews, drafts and request counts. |

- **macOS:** the Data Protection keychain if the app is signed with an application identifier, so the record stays on this Mac and out of backups. Other builds use the login keychain, where macOS may ask before a rebuilt copy can read it. Spoke never falls back from one to the other.
- **Windows:** files under `%LOCALAPPDATA%\SpokeMail\chatgpt`, encrypted with DPAPI for this Windows user.
- **Locked or unavailable store:** nothing is stored elsewhere, and `connect` stops before it opens the browser.

The mailbox names a record before the record is stored, so a crash can't leave a credential that nothing would delete. Removing a mailbox deletes its record first. If the store refuses, `remove` returns `unavailable` and the mailbox stays, so the user can try again.

If OpenAI issued credentials before a canceled or failed sign-in, a session can remain active at OpenAI. Spoke drops rejected credentials locally. It cannot prove that revoking a new token would leave existing sign-ins intact. Review connected apps in ChatGPT settings to end any unwanted session.
