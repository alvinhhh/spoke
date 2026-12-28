# Inbox research, 24 December 2026

These reports informed Spoke’s design and regression tests. They come from different releases and regions, so the table groups repeated observations without ranking them by frequency.

| Source | What people reported | Decision for Spoke |
|---|---|---|
| Superhuman [G2 reviews](https://www.g2.com/products/superhuman-mail/reviews?page=8) and [pricing feedback](https://www.g2.com/products/superhuman-mail/pricing) | Repeated praise for keyboard triage, reusable replies, split views and follow-ups. A reviewer found price hard to justify across a team and struggled to find older mail and attachments. Some reviews are incentivized. | Make shortcuts visible, keep snippets and reminders free, and show search coverage. Test old attachments. |
| Superhuman [US App Store](https://apps.apple.com/us/app/superhuman-mail/id1120837655?see-all=reviews) | Some like switching among work and personal accounts. Others want one combined list. A reviewer lost their place after switching apps. Older reviews may describe retired behavior. | Offer both scopes, keep the sender visible, and preserve drafts, selection and scroll position on return. |
| Slashy [Product Hunt](https://www.producthunt.com/products/slashy-3/reviews?filter=shoutouts) and [Tom’s Guide hands-on](https://www.tomsguide.com/ai/slashy-is-the-ai-email-app-replacing-notion-mail-heres-why) | Several launch reviewers like a unified inbox across many identities. One journalist found draft wording surprisingly close to their own replies. Both samples are small and positive. | Put a separate, editable suggestion beside the reply. Never infer agreement or silently transfer tone examples across accounts. |
| Slashy [mobile review](https://apps.apple.com/us/app/slashy-mail/id6759951027?platform=ipad) | One reviewer could not locate repeated filing reminders even through search. No independent diagnosis was available. | Put a renewal in the lowest priority group. Test remote discovery before backfill and local discovery after sync. Classification never controls indexing. |
| Shortwave [US App Store](https://apps.apple.com/us/app/shortwave-ai-email/id1559784681?see-all=reviews) | Reviewers value bundling related updates, bulk actions and keeping split conversations together. Their enthusiasm does not establish a universal preference. | Keep chronological mail as the baseline, add optional groups and a single undo for a batch. |
| Thunderbird for Android, open source [Play reviews](https://play.google.com/store/apps/details?id=net.thunderbird.android&hl=en), [search issue](https://github.com/thunderbird/thunderbird-android/issues/11377) and [unified inbox issue](https://github.com/thunderbird/thunderbird-android/issues/11376) | Reviewers appreciate privacy and choice. Reports of missing results and an unexplained blank list show how hard it is to distinguish a partial cache from a complete search. Issue reports are version-specific and do not prove a current defect. | Keep local results visible while provider search runs. Distinguish incomplete, offline, empty and failed states. Recheck account identity before displaying late results. |

Store descriptions, promotional copy and automatically generated review summaries were excluded from the user observations. The highest priority is reliable retrieval and reversible actions across mailboxes. Personalized wording is useful only after those basics work.

## Desktop navigation

[Slashy’s inbox views](https://help.slashy.com/features/email/inbox-views) keep mailbox navigation on the left and give each sidebar its own shortcut. [Superhuman’s Contact Pane](https://help.superhuman.com/hc/en-us/articles/46005778939789-Contact-Pane) puts recent exchanges beside the message. [Split Inbox](https://help.superhuman.com/hc/en-us/articles/46005619081101-Default-Split-Inbox) groups mail so the list stays easy to scan.

The [inbox](gallery.md#inbox) puts mailboxes on the left and contact history on the right. Moving from a work conversation to a personal one changes both the history and the address used for a new message, even when the contact is the same. The reader can replace the list or sit beside it. Either sidebar can collapse.

## Reply and Done

[Superhuman’s Instant Reply](https://help.superhuman.com/hc/en-us/articles/46005583725709-Instant-Reply) uses Return in a conversation. [Slashy’s shortcut guide](https://help.slashy.com/switching/gmail-migration) lists R, A and F for message actions and E for Done. Its [command palette](https://help.slashy.com/how-to-guides/command-palette) offers another way to reach those actions. [Gmail’s Undo Send](https://support.google.com/mail/answer/2819488?hl=en) keeps cancellation available after the editor closes.

In Spoke, Return opens a conversation from the list and replies to the sender in the reader. Reply all is a separate choice so a second Return never adds people. The shortcut, reader button and command palette open the same draft. The original stays above a Mac reply, with recipients and sender together. Send returns to mail with an Undo action. Done removes the conversation from Inbox and keeps it searchable.

[Gmail](https://support.google.com/mail/answer/6594?hl=en) uses Shift with Command or Ctrl and the first letter of Cc or Bcc. [Superhuman](https://help.superhuman.com/hc/en-us/articles/46005654497549-Auto-Bcc) uses the same Bcc shortcut. In Spoke, the shortcut moves the cursor straight to the address field and leaves the reply in place.

## Finding mail

[Slashy](https://help.slashy.com/features/search/overview) suggests operators as you type. [Superhuman](https://help.superhuman.com/hc/en-us/articles/46005672652301-Search) lets you combine filters with text, and [Gmail](https://support.google.com/mail/answer/6593?hl=en) puts common filters beside the results. In Spoke, toggling unread, starred or attachments edits the query in place. Removing a filter keeps quoted phrases, dates and the selected account. An empty search and a cleared inbox have different actions.

## Product comparisons

These are descriptions from the projects. They help identify features and setup costs. They do not measure quality, performance or market share.

| Product | Published behavior | Decision for Spoke |
|---|---|---|
| [Inbox Zero](https://www.getinboxzero.com/clean-inbox) | Connects to Google and Microsoft accounts and offers background drafting, organization and labeling. | Allow separate opt-ins for rules and suggested replies. Keep every result in chronological mail and searchable. Make clear that scheduled work can wait for the device. |
| [Better Mail](https://github.com/nerdyabhi/better-mail) | The development instructions include a backend, PostgreSQL and Redis. | Keep search, saved actions and the delivery queue in local encrypted storage. No server setup for the two-account sample or ordinary mail. |
| [Ohmail](https://github.com/trafficflowhq/ohmail) | Describes independent clients, optional self-hosting and a choice of local or cloud models. | Let users start without connecting another service. Keep the model choice and data permissions visible per mailbox. |
