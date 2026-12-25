# Local label rules

Each mailbox stores its rules, local labels, exceptions and undo history inside its encrypted database. Rules run on this device without a model or network request. They never edit provider labels, send mail, change a folder, mark a message read, or affect inbox visibility or classification.

## Set up a rule

Choose a label and at least one condition. All conditions must match the same message. For example, this rule labels receipts sent to a work address by one domain.

```json
{
  "action": "save",
  "rule": {
    "label": "Work receipts",
    "domain": "example.org",
    "subject": "receipt",
    "recipient": "me@work.example",
    "enabled": true
  }
}
```

- Use either `sender` for a complete address or `domain` for an exact domain. A subdomain needs its own rule. Use a bare address without a display name. Address comparison ignores ASCII case.
- `recipient` looks for a complete address in To or Cc.
- `subject` is a case-insensitive literal substring of up to 512 bytes. Punctuation has no special meaning.
- `hasAttachment` accepts true for messages with files and false for messages without files. Omit it to accept either.
- Label names are trimmed and limited to 80 characters. Double quotes and control characters are excluded. Names with the same lowercase form refer to one local label.

A mailbox can save up to 100 rules. Newsletters, Receipts and Travel are editable subject suggestions. Saving defaults to disabled. Enabling a rule labels the first complete local copy of each newly synced message, including newly downloaded history. Drafts and incomplete placeholders are skipped. A refresh of an existing complete message does not run new rules against it. Editing, disabling or deleting a rule leaves earlier labels intact.

## Existing messages

Preview the rule, select messages, then apply it to the reviewed IDs. Preview and apply work with an unsaved or disabled rule. Neither enables future labeling. Each page contains at most 100 matching messages, newest first. Applying a selection checks it against the current page in one transaction. A stale selection fails as a whole. Preview again to review the remaining matches.

Search with `label:Receipts` or `label:"Work receipts"`. A provider label of the same name can also match. Removing a local label creates an exception for that message and local label across all rules. Restore puts the label back. Bulk undo removes only labels still owned by that action. It leaves later manual decisions intact and makes the undone messages eligible for another preview. Deleting a message removes its local labels and exceptions.

## Mailbox commands

Pass a command to `Mailbox::rules` with the current Unix time in seconds. A rule can include an `id` returned by save. Omit the ID to create a new rule.

| Action | Other fields | Response |
| --- | --- | --- |
| `list` | — | `rules`, `suggestions`, `undo` entries with `receipt`, `label`, `count`, `at` |
| `save` | `rule` | `rule` with ID |
| `delete` | `id` | `deleted` |
| `preview` | `rule` | `matches`, `hasMore` |
| `apply` | `rule`, `messageIds` with 1–100 distinct IDs | `count`, `receipt` |
| `undo` | `receipt` | `count` |
| `labels` | `threadId` | `messages` with `messageId`, `labels`, `exceptions` |
| `remove`, `restore` | `messageId`, `label` | `changed` |
| `cleanup` | `sender` | `matches`, `hasMore` |

Each match has `messageId`, `threadId`, `sender`, `subject` and `at`. Times are Unix seconds. IDs and receipts are scoped to the current mailbox.

## Sender cleanup

Cleanup previews up to 100 inbox conversations from one exact sender. It returns the latest message of each eligible conversation. Each message must be at least seven days old, have a known date, and be in the inbox or archive. Mixed senders, stars, snoozes, drafts, queued mail, recent or active reminders and messages awaiting recheck exclude a conversation.

Cleanup is read-only. Immediately before a separately confirmed archive, verify every reviewed thread ID against `Mailbox::cleanup_candidates` for that sender. Use the normal archive and undo operations for those threads.
