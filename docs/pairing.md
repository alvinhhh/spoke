# Desktop pairing

Use a [local model](device-model.md) on a Mac or Windows PC to draft replies for Outlook, IMAP and POP3 accounts on your phone or tablet. Both devices must be on the same private network. Gmail writing stays on the device holding the mailbox.

The [pairing protocol](paired-device-api.md) has been tested with synthetic mail between two peers on one computer. Testing on physical phones with Wi-Fi, camera scanning, system credential storage and a real writing model is still pending.

## Remove a device

Open **Settings → Paired phones** on the computer or **Settings → Paired computer** on the phone. Remove a device or choose **Turn off pairing** to forget all devices. Removing or replacing a computer clears mailbox permissions. If you confirm a replacement and it fails, check those permissions before trying again.

## Draft a reply

1. On an Apple silicon Mac with macOS 26 or later and Apple Intelligence, open **Settings → Paired phones**. On a Windows PC with Phi Silica ready, open **Settings → Paired phones → Manage**. Windows requires the MSIX package. The direct installer and portable ZIP cannot host a writing model.
2. Turn on pairing. Select the address of the computer on a private network shared with the phone. Only confirm a network you trust. Choose **Start listening** and request a pairing code. If the firewall blocks access, decline the connection or use a different trusted network.
3. Open **Paired computer** on the phone. Turn on pairing, scan the code in Spoke, check the name of the computer, and confirm on both devices. The phone keeps a single pairing. Check the name and identifier before replacing one.
4. On the phone, choose which mailbox can use the computer. Open a conversation, save a reply and choose **Write with paired computer**. Review the excerpts on the phone, approve the request on the computer, then review the suggested reply on the phone before inserting it.
5. Choose **Stop listening** on the computer to end the session without forgetting the phone.

Windows offers private IPv4 and unique local IPv6 addresses on active Ethernet and Wi-Fi adapters. It listens on the selected address at port 48972. Closing the panel, switching away from the window, [locking or disconnecting the session](https://learn.microsoft.com/en-us/windows/win32/termserv/wm-wtssession-change), suspending the PC or receiving a [network change](https://learn.microsoft.com/en-us/uwp/api/windows.networking.connectivity.networkinformation.networkstatuschanged) stops the session. Return to the panel and confirm the network to resume. A firewall dialog may also take focus. Spoke never changes firewall settings.

## Flow

1. The desktop shows a QR code. It works once and for at most five minutes. Restarting the app ends it.
2. The phone scans it inside Spoke. The code holds the desktop's public key, so the phone knows that it reached the right computer before it sends anything.
3. The phone shows six digits. The phone's user confirms the desktop's name, and the desktop's user types the digits. A phone remembers one desktop, so it also names the one it would forget. Unless both users agree within two minutes, nothing is paired.
4. Approval on the phone sends the displayed text to the named computer. Anyone at the computer can see the text even if they decline to generate a reply.
5. A model on the desktop writes the text. The phone hands it out for review only while the pairing, account, thread, revision and expiry still match. Nothing is applied or sent.

Either user can remove the other device at any time, even while it is offline.

## What can cross the connection

| From | Message | Content |
|---|---|---|
| Phone, while pairing | join | The secret from the QR code and the phone's name |
| Phone, while pairing | approve, decline, saved | Nothing more |
| Phone, once paired | status | Nothing more |
| Phone, once paired | draft | A random request ID, the seconds left, the instruction and the approved excerpts |
| Desktop | ok | While pairing its name, with a finished draft the request ID and the text, otherwise nothing |
| Desktop | refused | One of seven fixed reasons |

An excerpt is plain text and a mark that says whether the phone's user wrote it. The account, thread and revision stay on the phone, which compares them itself when the text comes back. There is no message for a credential, command, file, attachment, recipient, mailbox search or send. An unknown message or field ends the connection.

## Protection

- **Encryption.** TLS 1.3 only, from rustls and ring, which the app already uses for HTTPS. The crate has no cryptography of its own. Each device creates an Ed25519 key, and each side accepts only keys it knows ([RFC 7250](https://www.rfc-editor.org/rfc/rfc7250)). While an invitation is open, the desktop also lets a new key connect, but only to present the secret from the QR code. Sessions are never resumed, so a removed phone cannot come back on an old one.
- **A copied QR code.** Someone who photographs the code can use it up, but the digits then appear on their device. The user has nothing to type, so nothing is paired. The digits are derived from the TLS session.
- **Addresses.** Both sides use only loopback and private addresses (10/8, 172.16/12, 192.168/16, 169.254/16, fc00::/7). The phone checks this before every connection, also for an address it stored earlier. A code cannot send a phone to the internet.
- **Removing a device.** It takes effect at once, whatever the storage does. Open prompts, a draft that is being written, approvals not sent yet and drafts not used yet all end with the pairing. Pairing again does not bring them back.
- **Restarts.** A removal is noted in the app's own storage before the secret store is changed. If the secret store is locked or the app is killed, the next start finishes the removal first. Until that works, nothing can be opened, so the desktop cannot listen.
- **Changed data.** Each TLS record carries its own proof. A changed one ends the connection. A complete message that came before it is genuine and still counts.
- **Strangers on the network.** One address gets at most four of the eight places for connections that have not said what they want. Request IDs are counted for each phone, so one phone cannot use up another's.
- **Clocks.** The two devices' clocks need not agree. An approval ends on the wall clock or the monotonic clock, whichever comes first. A clock correction cannot restore an expired approval. The desktop counts from the start of its handshake, so time spent receiving the request comes out of the approval window.

What it does not protect against:

- Others on the network can see that Spoke is pairing or asking for a draft, when, and roughly how much. The protocol names `spoke-pair/1` and `spoke-draft/1` are not encrypted. They can also block it.
- Anyone who can connect to the desktop learns its public key. The key stays the same, so a laptop that listens can be recognised on another network.
- The phone calls the same private address on every network. On the wrong one, whatever has that address sees `spoke-draft/1`, but not whose phone it is.
- A code from someone else's computer pairs the phone with that computer if its owner types the digits.
- A desktop sees the approved excerpts, can do anything with them and can return any text. The phone cannot tell which model wrote it, or whether one did. It treats the text as untrusted.
- The other device learns of a removal when it next makes contact. Until then, a phone can still show a draft that it already has.
- If the connection breaks in the last step of pairing, one side may keep an entry the other does not have. It does nothing. Pair again or remove it.
- The key exchange is not post-quantum. rustls marks its ring provider as deprecated for that reason. Changing it is a decision for the whole app.

| Limit | Value |
|---|---|
| Open invitations | 1, for up to 5 minutes |
| Pairing | 2 minutes, 3 tries at the digits. Text without six digits is not a try. |
| Connecting and stating a request | 10 seconds, 8 connections at once, 4 from one address |
| One message | 48 KiB, or 1 KiB while pairing |
| Excerpts | 50 with 16 KiB in total |
| Instruction, draft | 1 KiB, 16 KiB |
| One approval | At most 15 minutes left when it is sent |
| Open requests | 1 per phone. A newer one replaces it once it has reached the desktop. |
| Request IDs kept until they expire | 64 per phone. Further requests are refused. |
| Devices | 8 phones per desktop, 1 desktop per phone |
| Stored record | 2,560 bytes |

## Interfaces

Run these calls on worker threads. Those that wait take `cancel: &AtomicBool` and look at it at least every 32 milliseconds. `decline` takes none and may need two seconds to tell the other device. The crate's rustdoc has an example for each side.

| Desktop | Purpose |
|---|---|
| `Desktop::open(store, journal, name)` | Finishes earlier removals, then loads this desktop's key and phones. Stores nothing new. |
| `Desktop::reset(store, journal)` | Deletes everything without reading it, also a damaged record |
| `invite(address, lifetime)` → `Invitation` | Opens pairing to one phone. Draw `qr()`. |
| `cancel_invitation()` | Closes it again |
| `accept(socket, cancel)` → `Incoming` | Handles one connection from the host's listener |
| `Incoming::Phone(PendingPhone)` | Show `name()` and ask for the digits, then `approve(code, cancel)` or `decline()`. `replaces()` is the entry this same phone already has. |
| `Incoming::Draft(PendingDraft)` | Show `device()` and `brief()`, then `approve(cancel, draft)` or `decline()`. `draft` is the host's function that writes the text. It gets the brief and a flag that turns true when it should stop. |
| `Incoming::Status(Device)` | A phone checked in. Already answered. |
| `devices()`, `revoke(id)`, `erase()` | List phones, remove one, or turn pairing off |

| Phone | Purpose |
|---|---|
| `Phone::open(store, journal, name)`, `Phone::reset(store, journal)` | As on the desktop |
| `pair(Invitation::parse(text)?, cancel)` → `PendingDesktop` | Show `name()`, `code()` and the desktop in `replaces()`, then `approve(replaces, cancel)` or `decline()` |
| `desktop()`, `status(cancel)` → `Status` | The paired desktop, and whether it answers now |
| `DraftRequest::new(scope, instruction, excerpts)` | Checks limits and removes control characters. Show its `brief()`, which is all that leaves the phone. |
| `request.approve(&desktop)` → `ApprovedRequest` | Records the user's approval for one desktop. `send` accepts nothing else. |
| `send(approved, cancel)` → `Waiting` | Returns once the desktop has it |
| `waiting.wait(cancel)` → `Proposal` | The draft, or the reason there is none |
| `proposal.text(&current)` | The text, or `NotPaired`, `Expired`, `Scope` or `Stale` |
| `set_address(address)`, `forget()`, `erase()` | Note a new address, remove the desktop, or turn pairing off |

| Call | `Ok` means | An error means |
|---|---|---|
| `open` | Every earlier removal is finished | The storage is locked, damaged or failing, and a removed device may still be in it. Do not listen. Try again later or offer `reset`. |
| `revoke`, `forget` | The removal lasts | `NotPaired`: `revoke` knows no such phone. `Cancelled`: pairing was turned off, so the result of `erase` counts. Anything else: the device stays out until the app quits, but the removal could not be stored anywhere. Tell the user and call again. |
| `erase` | The record and this device's key are deleted | Pairing stays off until the app quits, but the record is still stored. Call again. |
| `reset` | Nothing is stored | Something is left. Call again. |

`Error::code()` gives stable names such as `offline` and `notPaired`. Errors contain no names, addresses, codes or mail text. Types that hold a secret, a name, an ID or mail text print nothing of it. `Device`, `Status`, `Target`, `Scope`, `Excerpt`, `Brief` and `DraftRequest` serialize to camelCase JSON.

| `Status` | Tell the user |
|---|---|
| `Online` | The desktop is ready |
| `Offline` | It did not answer. It may be asleep, on another network, or Spoke is closed. A blocked local network permission looks the same. |
| `Refused` | The desktop removed this phone. Pair again. |
| `WrongDevice` | Something else answered at that address |
| `NotPaired` | Nothing is paired |

Requests are never queued. A request that fails while offline needs a new approval.

## What the host has to do

**Turning it on and off**

- Keep the user's choice in the app's settings. When they turn pairing on, call `reset` and then `open`. That clears what an earlier installation or a failed `erase` left behind, because a keychain can outlive the app. On later starts, call only `open`. When they turn it off, stop listening and call `erase`. If that fails, call `reset` at the next start.
- Listen only after `open` succeeded. The crate opens no listener. Keep it in the Rust bridge, on one private address rather than all of them. When the network changes, stop until the user confirms that they trust it.
- Pass each socket to `accept` on its own worker. About ten workers are enough. Close further sockets while all are busy. An error from `accept` is about one connection, so show nothing and go on. A sandboxed Mac app needs the incoming connections entitlement, and a firewall may ask.

**Storage**

- `SecretStore` is protected storage on this device only. The trait has the shape of the one in `crates/plan`, which `crates/plan-vault` implements for macOS and Windows under the name of the ChatGPT sign-in. Give pairing a name of its own. The phones need an adapter. A record fits one [Windows credential](https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw). Its keys are `pairing.desktop` and `pairing.phone`.
- `Journal` is a file or table of the app and not the secret store, so that the two do not fail together. `save` returns once the note is on disk. A note is there only while a removal is unfinished. It holds the SHA-256 of the removed device's public key and when that device was paired, and no secret.
- Leave both out of backup and sync. Neither may ask the user anything. Report a locked store as `Locked`, never as a missing record. Open one `Desktop` or `Phone` per store, in one process.

**Consent**

- Call every `approve` from a visible confirmation and nowhere else.
- On the phone, check first that assistance is on for that account. Show the whole `brief()` and the desktop's name. While pairing, ask the user to scan only a code on their own computer. If `replaces()` names a desktop, say that it will be forgotten.
- On the desktop, show the brief and name the model that will write. Mail text arrives before anyone there has agreed to anything, so keep it out of notifications. Show one prompt for each phone.
- Never show or prefill the digits on the desktop. After `Invalid` the user can correct what they typed. It costs no try.
- While a prompt is open, call `check()` about once a second and close it on an error. Show names and mail text as plain text.

**The desktop's model**

- Use only a model that runs on this computer, such as the one in [device-model.md](device-model.md). `draft` gets text and returns text.
- Give it no tools, agents, MCP servers, files or network, and nothing that saves or sends. Do not look anything up in the desktop's own accounts for it. The [ChatGPT plan](chatgpt-api.md), the [Claude Code connector](handoff-api.md) and [Codex](local-codex.md) are not for this.
- Stop it when the flag turns true, and set a time limit of your own. `approve` returns only after `draft` does.

**Using the draft**

- Use a revision that changes with every new message in the thread and every edit to the draft.
- Read the current state from the mail store, never from `proposal.scope()`. Call `text` again right before inserting. Inserting is one action of the user, and sending is another.

**Scanning and connecting**

- On the desktop, draw the QR code dark on light with a border of four modules. Do not log, copy or save it on either side. Scan it inside the app, because another app could claim a link. Without a camera there is no other way to pair yet.
- Scanning needs the camera. iOS asks before a connection to the [local network](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy) and shows the text in `NSLocalNetworkUsageDescription`. Accepting connections on a Mac does not. Android needs [`ACCESS_LOCAL_NETWORK`](https://developer.android.com/privacy-and-security/local-network-permission) once the app targets API 37. A connection that fails while the system asks does not use up the code, so call `pair` again with the same text. After `Invitation` or `WrongDevice`, ask for a new code.
- Call `status` when the user looks at pairing or is about to ask for a draft, not in the background.
- The phone remembers one address. If the desktop's changes, pass the new one to `set_address` or pair again. The key still has to match.

**The bridge**

- Make approving and sending two calls, so that native code cannot send what nobody approved. Keep `Device`, `ApprovedRequest`, `Proposal` and the prompts in Rust and pass handles. Catch panics at the boundary.

## Evidence

24 December 2026, macOS 27.0 on an Apple M2, Rust 1.100.0, debug build:

```sh
cargo test --locked -p spoke-pair
cargo clippy --locked -p spoke-pair --all-targets -- -D warnings
```

80 tests and 3 documentation checks passed. Clippy had no warnings. 51 tests drive a phone and a desktop through the public interface. 27 use a peer that holds a genuine key and breaks the rules, or check rules that the public interface cannot reach. 2 run the apps as separate processes that share only a loopback connection, and kill them.

| Case | Tests |
|---|---|
| Pair, draft, restart | `a_draft_crosses_and_the_pairing_survives_a_restart`, `two_processes_pair_draft_restart_and_part` |
| Consent | `nothing_is_paired_unless_both_users_agree`, `a_phone_replaces_its_desktop_only_with_consent`, `every_draft_needs_its_own_approval`, and an example on `Phone::send` that must not compile |
| Removed | `revoking_cuts_a_phone_off_at_once_and_for_good`, `revoking_stops_a_draft_that_is_being_written`, `drafts_and_approvals_end_with_the_pairing` |
| Removed while saving | `turning_pairing_off_beats_a_pairing_that_is_being_saved`, `removing_a_phone_beats_its_pairing_that_is_being_saved`, `a_removal_during_another_save_is_not_undone`, `a_new_address_does_not_bring_a_removed_desktop_back` |
| Removed, then a failure or crash | `a_removal_lasts_even_if_the_secret_store_fails`, `a_removal_survives_a_crash_at_any_point`, `a_removal_covers_an_entry_that_was_put_back`, `a_removal_that_nothing_can_store_says_so` |
| Stored data | `nothing_is_stored_before_something_is_paired`, `damaged_storage_stops_everything_until_it_is_reset`, `a_failed_attempt_leaves_the_earlier_pairing_alone` |
| Least information | `nothing_about_the_thread_leaves_the_phone`, `nothing_private_is_printed`, `the_vocabulary_is_closed`, `pairing_and_drafts_do_not_mix` |
| Addresses | `only_local_addresses_are_used`, `a_stored_address_is_checked_before_it_is_dialled`, `invitations_are_short_lived_and_local` |
| Wrong device | `only_the_two_paired_devices_can_talk`, `the_code_has_to_come_from_the_phone_in_hand`, `an_unproven_refusal_is_not_taken_for_the_desktops` |
| Offline | `offline_is_visible_and_nothing_is_kept_for_later` |
| Replay | `an_invitation_works_once`, `only_one_of_several_simultaneous_phones_gets_in`, `a_request_id_counts_once`, `recorded_traffic_is_unreadable_and_useless` |
| Stale or expired | `a_proposal_fits_only_the_state_it_was_approved_for`, `approvals_run_out_everywhere` |
| Malformed | `the_phone_takes_only_a_well_formed_draft`, `the_phone_takes_only_the_answer_to_its_request`, `the_desktop_acts_only_on_a_well_formed_request`, `every_changed_byte_to_the_desktop_is_noticed`, `every_changed_byte_to_the_phone_is_noticed` |
| Oversize | `oversized_messages_stop_before_they_are_stored`, `a_desktop_that_never_stops_sending_is_cut_off` |
| Cancel and time limits | `cancelling_on_the_phone_stops_the_work_on_the_desktop`, `waiting_for_a_silent_device_can_be_cancelled`, `a_silent_or_slow_peer_runs_into_the_time_limit`, `a_prompt_that_is_over_lets_the_other_device_go` |
| Shared limits | `one_phone_cannot_use_up_what_the_others_need`, `strangers_cannot_tie_up_the_desktop` |
| Typing the digits | `a_slip_of_the_keyboard_is_not_a_guess` |
| Native listeners | `a_phone_that_hangs_up_does_not_end_a_native_host` |

Checked by hand, not part of the suite:

- 58 deliberate bugs in a copy of the crate, one at a time, such as a removal that a restart undoes, a prompt that outlives its key and an address that is not checked. For each, at least one test failed or did not finish in time. One of them, writing without protection from SIGPIPE, matters only on Linux and Android, so it was tried on the emulator below.
- The same tests as native programs on an Android 16 emulator, which has a Linux kernel. All passed.
- Repeated runs on a heavily loaded computer, among them more than 40 of each test that changes single bytes on the way. None failed.
- The library and its tests also compile for iOS and Windows without warnings.

On 25 December, the [Windows checks](../native/windows/Smoke/PairingSessionTests.cs) exercised local address selection, cancellation during startup, request expiry, late model output and model failure with stand-ins. The C# binding opened two synthetic accounts using the optimized Rust library on macOS. Enabling pairing and restarting preserved the setting without opening a listener. Disabling and restarting cleared it. These tests did not launch the WinUI panel.

## Not done yet

- The shared engine stores device keys and the removal journal in separate SQLCipher databases. Validate backup exclusion, device loss and recovery on each shipping platform.
- No run on a real phone or tablet, on iOS or Windows, on a desktop Linux, over Wi-Fi, or with a real camera, keychain, firewall prompt or permission prompt.
- No real model has written a draft through it.
- That the desktop refuses a connection from outside the private ranges cannot be tried over loopback. Only the list of ranges is tested.
- A device that vanishes without closing the connection, such as a sleeping laptop, should be noticed by TCP keepalive within about a minute. That is not tested. The approval's expiry ends the wait in any case.
- A phone that suspends the app loses its connection. The request then ends and needs a new approval. That is not tested on a device.
- The desktop forgets request IDs when it restarts. A recording still cannot be replayed, because every connection has new keys.
- IPv6 link-local and VPN addresses such as 100.64/10 are refused.
- A third-party security audit is still outstanding.
