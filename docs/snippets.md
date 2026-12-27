# Composer snippets

Short texts the user keeps to insert into messages. Each mailbox has its own list, encrypted with its mail on this device. Snippets work on every system and without AI. Nothing sends or syncs the list, and no assistant reads it.

## Insert text in a draft

In a draft, press **Option + Command + K** on Mac or **Ctrl + Shift + K** on Windows. On a phone, open the composer menu and choose **Insert snippet**.

Search by name or a few words of the saved text. Name matches appear first. On desktop, use the arrow keys to choose a result and Return or Enter to insert it. On a phone, tap a result. Insertion replaces the selected text or adds the snippet at the cursor.

## Mailbox commands

Every request is `{"op":"snippets","accountId":String,"action":…}` and follows [bindings.md](bindings.md).

| action | Fields | Effect |
|---|---|---|
| list | | None. |
| save | name:String, text:String | Adds a snippet with a new ID and revision 1. |
| save | id:String, revision:Long, name:String, text:String | Replaces that snippet and raises its revision by one. The ID stays. |
| delete | id:String, revision:Long | Deletes that snippet. |

Each success returns the mailbox's whole list, so replace the one on screen. It is a Snippet[], where a Snippet is {id:String,accountId:String,revision:Long,name:String,text:String}. It is sorted by name in Unicode order, ignoring case.

A new mailbox starts with "Find a time", "Follow up" and "Thank you". These are ordinary snippets. Once the user deletes them all, the list stays empty.

## Limits

- A mailbox holds up to 100 snippets.
- A name has 1–80 characters. White space at its ends is dropped, and any other run of it, line breaks included, becomes one space. A mailbox uses each name once, ignoring case.
- A text has 1–10,000 characters and can't be blank. Line endings become `\n`. Nothing else in it changes, including spaces at either end.
- Neither can contain control characters (a text may have tabs and line breaks), marks that override the text direction (U+202A–U+202E, U+2066–U+2069) or tag characters (U+E0000–U+E007F). They are refused, not removed. A phone number copied from a contact can bring such marks along. The flags of England, Scotland and Wales are written with tag characters.

Characters are Unicode scalar values, as in Swift's `unicodeScalars.count`.

## Errors

| Code | Meaning |
|---|---|
| invalid | The name or text breaks a limit, the list is full, a field is missing, or `save` has only one of `id` and `revision`. |
| conflict | Another snippet has this name, or this one has a newer revision. Get the list again. If the revision still matches, it was the name. |
| unavailable | This mailbox has no snippet with that ID. It was deleted, or belongs to another mailbox. |
| wrongAccount | The mailbox is gone. |

An error changes nothing. Keep what the user typed.

## In the app

- Offer only the list of the draft's own mailbox.
- Insert `text` as plain text at the cursor in the message. Don't fill in placeholders, read it as Markdown or HTML, or use it for recipients or the subject. Inserting never sends.
- Send `id` and `revision` back as they came. Never make up an ID.
- Removing a mailbox deletes its snippets. If the same account is added again, it starts over with new IDs.
