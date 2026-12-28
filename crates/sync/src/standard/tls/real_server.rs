//! GreenMail delivers one submission to the To, Cc and Bcc mailboxes.
//! Only the TCP destination and trust root are test-specific.
use super::*;
use crate::DeliveryOptions;
use crate::standard::{imap, incoming::Incoming, pop3, smtp};
use spoke_model::{Account, Draft, Provider};
use std::{fs, path::PathBuf};
use zeroize::Zeroizing;

const HOST: &str = "mail.example.test";

fn connect(port: u16, host: &'static str, trust: Arc<ClientConfig>) -> Result<Secure> {
    loopback(
        host,
        port,
        Instant::now() + IO_TIMEOUT,
        None,
        Arc::default(),
        trust,
    )
}

#[test]
#[ignore = "run python3 scripts/mail-server/test.py to start GreenMail"]
fn smtp_delivery_over_imap_and_pop3() {
    let dir =
        PathBuf::from(std::env::var_os("SPOKE_MAIL_TEST_DIR").expect("missing test directory"));
    let users = Zeroizing::new(fs::read_to_string(dir.join("users")).unwrap());
    let fields = users.lines().collect::<Vec<_>>();
    let &[
        sender,
        smtp_password,
        recipient,
        password,
        cc,
        cc_key,
        blind,
        blind_key,
        _,
        _,
    ] = fields.as_slice()
    else {
        panic!("invalid mailbox configuration");
    };
    let ports = fs::read_to_string(dir.join("ports")).unwrap();
    let ports: Vec<u16> = ports.lines().map(|p| p.parse().unwrap()).collect();
    let &[smtps, imaps, pop3s] = ports.as_slice() else {
        panic!("invalid listener configuration");
    };
    let trust = test_config(fs::read(dir.join("server.der")).unwrap()).unwrap();
    assert!(matches!(
        connect(smtps, HOST, config()),
        Err(Error::Certificate)
    ));
    assert!(matches!(
        connect(smtps, "wrong.example.test", trust.clone()),
        Err(Error::Certificate)
    ));
    let open = |port| connect(port, HOST, trust.clone()).expect("verified implicit TLS");

    assert_eq!(
        smtp::probe(open(smtps), sender, password, false),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        imap::probe(
            imap::Endpoint::new(Incoming::Implicit(open(imaps)), HOST),
            recipient,
            smtp_password
        ),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        pop3::probe(Incoming::Implicit(open(pop3s)), recipient, smtp_password),
        Err(Error::Unauthorized)
    );

    let account = Account {
        id: "sender".into(),
        provider: Provider::Imap,
        email: sender.into(),
        name: String::new(),
        aliases: vec![],
        signature: String::new(),
        sample: false,
    };
    let nonce = rand::random::<u128>();
    let id = format!("{nonce:x}@example.test");
    let draft = Draft {
        account_id: account.id.clone(),
        to: recipient.into(),
        cc: cc.into(),
        bcc: blind.into(),
        subject: format!("Delivery {nonce:x}"),
        body: format!("Test {nonce:x}\n.Second line"),
        ..Draft::default()
    };
    smtp::submit(
        open(smtps),
        sender,
        smtp_password,
        false,
        &account,
        &draft,
        None,
        &id,
        &DeliveryOptions::default(),
    )
    .expect("SMTP submission");

    for (role, address, key) in [
        ("recipient", recipient, password),
        ("cc", cc, cc_key),
        ("blind", blind, blind_key),
    ] {
        let (imap, _) = imap::page(
            imap::Endpoint::new(Incoming::Implicit(open(imaps)), HOST),
            address,
            key,
            role,
            None,
            10,
            false,
        )
        .expect("IMAP receive");
        let (pop, _) = pop3::page(
            Incoming::Implicit(open(pop3s)),
            address,
            key,
            role,
            None,
            10,
        )
        .expect("POP3 receive");
        for (protocol, page) in [("IMAP", imap), ("POP3", pop)] {
            assert_eq!(page.messages.len(), 1, "{protocol} {role} message count");
            let message = &page.messages[0];
            assert!(message.internet_id == id, "{protocol} {role} Message-ID");
            assert!(message.from == sender, "{protocol} {role} sender");
            assert!(message.to == [recipient], "{protocol} {role} To");
            assert!(message.cc == [cc], "{protocol} {role} Cc");
            assert!(message.bcc.is_empty(), "{protocol} {role} Bcc");
            assert!(
                message.subject == draft.subject,
                "{protocol} {role} subject"
            );
            assert!(
                message.body.replace("\r\n", "\n").trim_end() == draft.body,
                "{protocol} {role} body"
            );
        }
    }
}
