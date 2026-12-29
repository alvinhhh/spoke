//! A stand-in for the app, with one made-up conversation. The simulated host uses it too.
use spoke_handoff::{App, Live, Route, Settings, Target};
use spoke_model::{Account, Draft, Message, Provider};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

pub const OWNER: &str = "alex@northwind.example";
pub const MAYA: &str = "maya@paper.example";

/// The app's saved records. Tests change them behind the host's back.
#[derive(Clone)]
pub struct Records {
    pub live: Arc<Mutex<Option<Live>>>,
    pub changes: Arc<AtomicUsize>,
    /// Hold this to keep the app busy while the host asks for records.
    pub busy: Arc<Mutex<()>>,
    pub asked: Arc<AtomicUsize>,
}

impl App for Records {
    fn live(&self, _: &Target) -> Option<Live> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let _busy = self.busy.lock().unwrap();
        self.live.lock().unwrap().clone()
    }

    fn changed(&self) {
        self.changes.fetch_add(1, Ordering::SeqCst);
    }
}

impl Records {
    pub fn new(live: Live) -> Self {
        Self {
            live: Arc::new(Mutex::new(Some(live))),
            changes: Arc::default(),
            busy: Arc::default(),
            asked: Arc::default(),
        }
    }

    pub fn now(&self) -> Live {
        self.live.lock().unwrap().clone().unwrap()
    }

    pub fn edit(&self, change: impl FnOnce(&mut Live)) {
        change(self.live.lock().unwrap().as_mut().unwrap());
    }
}

pub fn message(id: &str, at: i64, from: &str, to: &[&str], body: &str) -> Message {
    Message {
        account_id: "work".into(),
        id: id.into(),
        thread_id: "quote".into(),
        from: from.into(),
        to: to.iter().map(|a| a.to_string()).collect(),
        subject: "Revised quote for the print run".into(),
        body: body.into(),
        at,
        folder: "inbox".into(),
        revision: format!("{id}-1"),
        ..Default::default()
    }
}

/// The sample conversation as if it came from a connected mailbox.
pub fn connected(provider: Provider) -> Live {
    let mut live = sample();
    live.account.sample = false;
    live.account.provider = provider;
    live
}

/// A supplier corrects a price, the owner has answered once, and a reply is being written.
pub fn sample() -> Live {
    let mut settings = Settings::new("work");
    settings.route = Route::ClaudeCode;
    Live {
        settings,
        account: Account {
            id: "work".into(),
            provider: Provider::Gmail,
            email: OWNER.into(),
            name: "Alex Morgan".into(),
            aliases: vec!["studio@northwind.example".into()],
            signature: "Alex Morgan\nNorthwind Studio".into(),
            sample: true,
        },
        sender: OWNER.into(),
        messages: vec![
            message(
                "q1",
                100,
                MAYA,
                &[OWNER],
                "Hi Alex,\n\nThe estimate for 400 copies is USD 800.\n\nMaya",
            ),
            message(
                "q2",
                200,
                OWNER,
                &[MAYA],
                "Thanks. Does that include delivery?\n\nAlex Morgan\nNorthwind Studio",
            ),
            message(
                "q3",
                300,
                MAYA,
                &[OWNER],
                "A correction: the new quote is USD 650, including delivery.\nCan you confirm by \
Friday?",
            ),
        ],
        draft: Draft {
            id: "d1".into(),
            account_id: "work".into(),
            thread_id: Some("quote".into()),
            to: MAYA.into(),
            subject: "Re: Revised quote for the print run".into(),
            body: "unsent words of mine".into(),
            revision: 7,
            ..Default::default()
        },
    }
}
