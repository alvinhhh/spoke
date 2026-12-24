//! Version-one native command contract. Never derive Debug for payloads that may contain mail or credentials.
use serde::Deserialize;
use spoke_model::{Draft, Mutation, Provider, ThreadKey};
use spoke_store::View;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    New,
    Reply,
    ReplyAll,
    Forward,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Request {
    Accounts,
    Signature {
        account_id: String,
        text: String,
    },
    Sample,
    List {
        account_id: Option<String>,
        view: Option<View>,
        query: Option<String>,
        limit: Option<usize>,
        offset: Option<usize>,
    },
    Thread {
        account_id: String,
        thread_id: String,
    },
    Attachment {
        account_id: String,
        message_id: String,
        index: usize,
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
    },
    Identity {
        account_id: String,
        draft: Draft,
    },
    Save {
        draft: Draft,
    },
    DraftRows {
        account_id: Option<String>,
        limit: Option<usize>,
        offset: Option<usize>,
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
    },
    Queue {
        draft: Draft,
    },
    Outbox {
        account_id: Option<String>,
    },
    CancelSend {
        account_id: String,
        draft_id: String,
    },
    Tick,
    Changes {
        since: u64,
    },
    Remove {
        account_id: String,
        discard_unsent: Option<bool>,
    },
    Connect {
        provider: Provider,
        token: String,
        expected_id: Option<String>,
    },
    Sync {
        account_id: String,
        token: String,
    },
    RemoteSearch {
        account_id: String,
        token: String,
        query: String,
    },
    GoogleStart {
        client_id: String,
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
    },
    Summary {
        account_id: String,
        thread_id: String,
    },
    Status {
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
    GetStyle {
        account_id: String,
    },
    CheckSuggestion {
        account_id: String,
        proposal_id: String,
        draft: Draft,
    },
    ApplySuggestion {
        account_id: String,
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
    Predraft {
        account_id: String,
        thread_id: String,
    },
}
