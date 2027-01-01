//! Version-one native command contract. Never derive Debug for payloads that may contain mail or credentials.
use serde::Deserialize;
use spoke_model::{Draft, Mutation, Provider, ThreadKey};
use spoke_store::View;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    New,
    Reply,
    ReplyAll,
    Forward,
}

/// Legacy clients send one string. A paired login must carry both fields in
/// the same value, so an older engine rejects it instead of sharing the first.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum ServerPassword {
    Shared(Zeroizing<String>),
    Separate {
        incoming: Zeroizing<String>,
        outgoing: Zeroizing<String>,
    },
}

/// A read uses the registered mailbox's own transport. Reject a payload
/// that contains more than one kind of credential before opening any socket.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields, rename_all_fields = "camelCase")]
pub enum ReplyAccess<Password = String> {
    Provider { token: String },
    Standard { app_password: Password },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeSource {
    pub id: String,
    pub version: Option<String>,
}

#[derive(Deserialize)]
pub struct ViewedMessage {
    pub id: String,
    pub revision: String,
    #[serde(rename = "contentVersion")]
    pub content_version: Option<String>,
    #[serde(default, rename = "bodyMissing")]
    pub body_missing: bool,
}

/// All choices must be present even if a mailbox default was used.
/// Never opt a send into a footer or an image based on a missing flag.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewedDelivery {
    pub origin: Option<String>,
    pub pixel: bool,
    pub receipt: bool,
    pub spoke_footer: bool,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Request {
    FollowUp {
        account_id: String,
        #[serde(flatten)]
        command: FollowUpCommand,
    },
    ReminderAlerts {
        #[serde(flatten)]
        command: ReminderAlertsCommand,
    },
    #[cfg(feature = "benchmark")]
    BenchmarkSeed {
        per_account: Option<usize>,
    },
    #[cfg(feature = "benchmark")]
    BenchmarkBackfill {
        account_id: String,
    },
    Accounts,
    Snippets {
        #[serde(flatten)]
        command: crate::snippets::Command,
    },
    Signature {
        account_id: String,
        text: String,
    },
    Sample,
    InboxCounts {
        account_id: Option<String>,
    },
    FolderBadges {
        account_id: Option<String>,
    },
    List {
        account_id: Option<String>,
        view: Option<View>,
        query: Option<String>,
        limit: Option<usize>,
        offset: Option<usize>,
    },
    ContactContext {
        account_id: String,
        thread_id: String,
    },
    ContactMessages {
        account_id: String,
        source_thread_id: String,
        thread_id: String,
        email: String,
    },
    Thread {
        account_id: String,
        thread_id: String,
    },
    Attachment {
        account_id: String,
        message_id: String,
        index: usize,
        file_version: String,
    },
    PreviewAttachment {
        account_id: String,
        message_id: String,
        index: usize,
        file_version: String,
    },
    Achievements {
        account_id: String,
        offset_minutes: i32,
        action: spoke_store::achievements::AchievementAction,
    },
    Rules {
        account_id: String,
        #[serde(flatten)]
        command: spoke_store::rules::RulesCommand,
    },
    CleanupArchive {
        account_id: String,
        sender: String,
        thread_ids: Vec<String>,
    },
    MarkViewedRead {
        account_id: String,
        thread_id: String,
        messages: Vec<ViewedMessage>,
    },
    Mutate {
        keys: Vec<ThreadKey>,
        action: Mutation,
    },
    Snooze {
        keys: Vec<ThreadKey>,
        until: i64,
    },
    Undo {
        receipt: String,
    },
    Compose {
        account_id: String,
        thread_id: Option<String>,
        mode: Mode,
        sender: Option<String>,
        expected_source: Option<ComposeSource>,
    },
    BeginReply {
        account_id: String,
        thread_id: String,
        mode: Mode,
        sender: Option<String>,
        expected_source: Option<ComposeSource>,
    },
    ReplySource {
        account_id: String,
        thread_id: String,
        draft_id: String,
    },
    ReplyConversation {
        account_id: String,
        thread_id: String,
        draft_id: String,
        message_id: Option<String>,
    },
    SenderOptions {
        account_id: String,
        draft_id: Option<String>,
    },
    CopyFromPrimary {
        account_id: String,
        draft_id: String,
        sender: String,
        expected_revision: i64,
    },
    Identity {
        account_id: String,
        draft: Draft,
    },
    Save {
        draft: Draft,
        expected_revision: Option<i64>,
    },
    RecoverDraft {
        draft: Draft,
        sender: String,
        recovery_id: Option<String>,
        restore_delivery: Option<spoke_store::tracking::RestoreDelivery>,
        #[serde(default)]
        undo_discard: bool,
    },
    MailboxOverview {
        account_id: Option<String>,
        draft_account_id: Option<String>,
        #[serde(default)]
        include_saved_searches: bool,
        #[serde(default)]
        include_preview: bool,
        limit: Option<usize>,
        offset: Option<usize>,
    },
    DraftRows {
        account_id: Option<String>,
        #[serde(default)]
        include_preview: bool,
        limit: Option<usize>,
        offset: Option<usize>,
    },
    DraftCc {
        account_id: String,
        draft_id: String,
        expected_revision: i64,
    },
    ThreadDraftRows {
        account_id: String,
        thread_id: String,
        #[serde(default)]
        include_preview: bool,
        limit: Option<usize>,
        offset: Option<usize>,
    },
    OpenThreadDraft {
        account_id: String,
        thread_id: String,
        draft_id: String,
        expected_revision: i64,
        require_single: bool,
    },
    OpenDraft {
        account_id: String,
        draft_id: String,
    },
    RetryDraft {
        account_id: String,
        draft_id: String,
    },
    KeepLocal {
        account_id: String,
        draft_id: String,
    },
    DeliveryIssues {
        account_id: String,
    },
    Abandon {
        account_id: String,
        draft_id: String,
        internet_id: String,
        confirmed: bool,
    },
    Drafts {
        account_id: Option<String>,
    },
    Discard {
        account_id: String,
        draft_id: String,
        expected_revision: Option<i64>,
    },
    Queue {
        #[serde(default)]
        acknowledge_group: bool,
        draft: Draft,
        expected_revision: Option<i64>,
        sender: Option<String>,
        #[serde(default)]
        acknowledge_missing: bool,
        undo_seconds: Option<u8>,
    },
    QueueSeparately {
        draft: Draft,
        expected_revision: Option<i64>,
        sender: Option<String>,
        #[serde(default)]
        acknowledge_missing: bool,
        undo_seconds: Option<u8>,
        recipient_count: u32,
        delivery: ReviewedDelivery,
    },
    QueueAndDone {
        #[serde(default)]
        acknowledge_group: bool,
        draft: Draft,
        expected_revision: Option<i64>,
        sender: Option<String>,
        #[serde(default)]
        acknowledge_missing: bool,
        undo_seconds: Option<u8>,
    },
    Outbox {
        account_id: Option<String>,
    },
    DeliverySchedule,
    RescheduleSend {
        account_id: String,
        draft_id: String,
        ticket: String,
        until: i64,
    },
    CancelSend {
        account_id: String,
        draft_id: String,
        ticket: Option<String>,
        expected_revision: Option<i64>,
    },
    SendState {
        account_id: String,
        draft_id: String,
        ticket: String,
    },
    Tick,
    Changes {
        since: u64,
    },
    Remove {
        account_id: String,
        discard_unsent: Option<bool>,
    },
    MailSettings {
        email: String,
    },
    ServerSettings {
        account_id: String,
    },
    ConnectStandard {
        settings: spoke_sync::standard::MailServerSettings,
        app_password: ServerPassword,
        expected_id: Option<String>,
    },
    PrepareStandard {
        settings: spoke_sync::standard::MailServerSettings,
        app_password: ServerPassword,
        expected_id: Option<String>,
    },
    ResumeStandard {
        account_id: String,
        receipt: String,
    },
    SyncStandard {
        account_id: String,
        app_password: ServerPassword,
        #[serde(default)]
        background: bool,
    },
    ConfirmAddress {
        account_id: String,
        previous_address: String,
        new_address: String,
        challenge: String,
    },
    Connect {
        provider: Provider,
        token: String,
        expected_id: Option<String>,
    },
    Sync {
        account_id: String,
        token: String,
        #[serde(default)]
        inbox_first: bool,
    },
    CheckReplies {
        account_id: String,
        #[serde(flatten)]
        access: ReplyAccess,
    },
    BackgroundSync {
        account_id: String,
        token: String,
        #[serde(default)]
        inbox_first: bool,
    },
    LoadMessage {
        account_id: String,
        thread_id: String,
        message_id: String,
        message_revision: String,
        #[serde(flatten)]
        access: ReplyAccess,
    },
    RemoteSearch {
        account_id: String,
        token: String,
        query: String,
    },
    GoogleStart {
        client_id: String,
        login_hint: Option<String>,
    },
    GoogleCancel {
        session: String,
    },
    GoogleFinish {
        session: String,
    },
    GoogleRefresh {
        client_id: String,
        refresh_token: String,
    },
    SetLocalAI {
        account_id: String,
        enabled: bool,
    },
    #[serde(rename = "setLocalAi")]
    SetLocalAi {
        account_id: String,
        enabled: bool,
    },
    Suggest {
        account_id: String,
        thread_id: Option<String>,
        instruction: String,
        draft: Draft,
        #[serde(default)]
        has_attachments: bool,
    },
    Summary {
        account_id: String,
        thread_id: String,
        messages: Option<Vec<ViewedMessage>>,
    },
    Status {
        account_id: String,
    },
    DismissLostEdits {
        account_id: String,
    },
    Retry {
        account_id: String,
    },
    Reminders {
        account_id: String,
    },
    Dismiss {
        account_id: String,
        draft_id: String,
    },
    Classify {
        account_id: String,
        thread_id: String,
        category: Option<String>,
    },
    SaveSearch {
        account_id: String,
        name: String,
        query: Option<String>,
    },
    Searches {
        account_id: String,
    },
    SavedSearches {
        account_id: Option<String>,
    },
    EditSavedSearch {
        account_ids: Vec<String>,
        name: String,
        query: String,
        remove: bool,
    },
    SearchFilters {
        account_id: String,
        text: String,
    },
    Style {
        account_id: String,
        message_ids: Vec<String>,
        recipient: Option<String>,
        consent: bool,
    },
    ClearStyle {
        account_id: String,
    },
    #[serde(rename = "getAI")]
    GetAI {
        account_id: String,
    },
    GetStyle {
        account_id: String,
    },
    CheckSuggestion {
        account_id: String,
        proposal_id: String,
        draft: Draft,
    },
    SuggestionWarnings {
        account_id: String,
        proposal_id: String,
        draft: Draft,
        edited_body: String,
        #[serde(default)]
        has_attachments: bool,
    },
    ApplySuggestion {
        account_id: String,
        expected_revision: Option<i64>,
        proposal_id: String,
        draft: Draft,
        edited_body: Option<String>,
    },
    CancelSuggestion {
        account_id: String,
        proposal_id: String,
    },
    EditStyle {
        account_id: String,
        profile: spoke_ai::StyleProfile,
    },
    SetPredraft {
        account_id: String,
        enabled: bool,
        paused: bool,
        daily_limit: u32,
        excluded_senders: Vec<String>,
    },
    OpenActivity {
        account_id: Option<String>,
        #[serde(default)]
        refresh: bool,
        #[serde(default)]
        status_only: bool,
    },
    Tracking {
        account_id: String,
        #[serde(flatten)]
        command: crate::online::tracking::Command,
    },
    ReaderImages {
        account_id: String,
        #[serde(flatten)]
        command: crate::reader_images::Command,
    },
    Endpoint {
        #[serde(flatten)]
        command: crate::endpoint::Command,
    },
    Pairing {
        #[serde(flatten)]
        command: crate::pairing::Command,
    },
    DeviceModel {
        #[serde(flatten)]
        command: crate::device_model::Command,
    },
    Predraft {
        account_id: String,
        thread_id: String,
    },
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    Chatgpt {
        #[serde(flatten)]
        command: crate::chatgpt::Command,
    },
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    Handoff {
        #[serde(flatten)]
        command: crate::handoff::Command,
    },
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReminderAlertsCommand {
    List {},
    Set {
        account_id: String,
        enabled: bool,
    },
    Acknowledge {
        account_id: String,
        id: String,
        revision: String,
    },
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum FollowUpCommand {
    List {
        thread_id: String,
    },
    Dismiss {
        thread_id: String,
        draft_id: String,
        revision: String,
    },
    Reschedule {
        thread_id: String,
        draft_id: String,
        revision: String,
        due: i64,
    },
    Undo {
        receipt: String,
    },
}
