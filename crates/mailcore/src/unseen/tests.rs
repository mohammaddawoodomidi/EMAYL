// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
use std::sync::Arc;
use std::time::Duration;

use secrecy::SecretString;

use super::*;
use crate::account::{AccountId, AuthMethod, Security, ServerConfig};
use crate::email::EmailAddress;
use crate::imap::testserver::{self as srv, Behavior, CertFlaw, make_pki};
use crate::net::{Timeouts, client_config_with_extra_roots};
use crate::oauth::{HttpReply, OAuthClients, OAuthError, TokenManager};
use crate::secrets::{MemorySecretStore, SecretKind, SecretStore};

struct NoNet;
impl TokenTransport for NoNet {
    async fn post_form(&self, _u: &str, _b: String) -> Result<HttpReply, OAuthError> {
        Err(OAuthError::Transient("no network in tests".into()))
    }
}

fn timeouts() -> Timeouts {
    let s = Duration::from_secs(5);
    Timeouts {
        dns: s,
        connect: s,
        tls: s,
        greeting: s,
        command: s,
    }
}

async fn until(h: &UnseenHandle, want: u32) {
    for _ in 0..250 {
        if h.count() == Some(want) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the count never became {want}; it is {:?}", h.count());
}

/// Runs `watch` against a mock server whose account password is `saved`.
async fn with_server<F, Fut>(saved: &str, body: F)
where
    F: FnOnce(srv::MockServer, UnseenHandle) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let pki = make_pki(CertFlaw::None);
    let server = srv::start(Behavior::default(), &pki).await;
    let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
    let account = Account {
        id: AccountId::generate(),
        display_name: "Alice".into(),
        email: EmailAddress::parse("alice@example.com").unwrap(),
        imap: ServerConfig {
            host: "localhost".into(),
            port: server.port,
            security: Security::Tls,
        },
        imap_username: "alice".into(),
        smtp: ServerConfig {
            host: "localhost".into(),
            port: 1,
            security: Security::Tls,
        },
        smtp_username: "alice".into(),
        auth: AuthMethod::Password,
    };
    secrets
        .set(
            &account.id,
            SecretKind::Password,
            &SecretString::from(saved.to_owned()),
        )
        .unwrap();
    let tls = client_config_with_extra_roots(vec![pki.ca.clone()]).unwrap();
    let tokens = TokenManager::new(secrets.clone(), NoNet);
    let clients = OAuthClients::default();
    let env = Env {
        secrets: &secrets,
        tokens: &tokens,
        clients: &clients,
        tls: &tls,
        timeouts: timeouts(),
    };
    let (handle, ctl) = unseen_channel();
    let watch = run_unseen_watch(&env, &account, ctl, Duration::from_millis(60));
    let driver = body(server, handle);
    tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(watch, driver);
    })
    .await
    .expect("the test took too long");
}

#[tokio::test]
async fn the_count_follows_the_unread_mail_without_reading_it() {
    with_server("s3cret", |server, h| async move {
        // The mock inbox may start with mail of its own: count from wherever it is.
        for _ in 0..250 {
            if h.count().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let base = h.count().expect("a first count");
        let first = server.add_message("one", "x");
        server.add_message("two", "y");
        until(&h, base + 2).await;
        // Read elsewhere: the number goes down by itself.
        server.set_flag(first, "\\Seen", true);
        until(&h, base + 1).await;
        // A new message arrives.
        server.add_message("three", "z");
        until(&h, base + 2).await;
        h.stop();
    })
    .await;
}

#[tokio::test]
async fn a_refused_sign_in_ends_the_watching_quietly() {
    // The loop returns by itself (the join in `with_server` would otherwise wait for the
    // stop that this driver never sends) and reports no number.
    with_server("not-the-password", |server, h| async move {
        server.add_message("one", "x");
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(h.count(), None);
    })
    .await;
}

#[tokio::test]
async fn stopping_before_the_first_answer_ends_the_loop() {
    with_server("s3cret", |_server, h| async move {
        h.stop();
    })
    .await;
}
