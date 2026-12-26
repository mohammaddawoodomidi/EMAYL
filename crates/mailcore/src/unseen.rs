// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Counting unread mail while the mail itself is locked.
//!
//! The full sync loop ([`crate::syncer`]) needs the opened mail store, so it stops when the
//! program locks. A person who chose "keep running in the background" still wants to see on
//! the icon that new mail has arrived, so this smaller loop asks each server one thing only:
//! how many messages in the inbox are unread (IMAP `STATUS`). It reads no subject, sender or
//! text, stores nothing, and keeps nothing but one number per account in memory.
//!
//! Problems are never shown: if the server cannot be reached the number is simply not updated,
//! and a sign-in that is refused ends the watching for that account (retrying a wrong password
//! could get the account locked). Opening the program again restarts the normal sync.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Notify, watch};

use crate::account::Account;
use crate::imap::connect_account;
use crate::net::FailureKind;
use crate::oauth::TokenTransport;
use crate::sender::Env;

/// How often the number is asked for while locked.
pub const DEFAULT_EVERY: Duration = Duration::from_secs(120);
/// The first wait after a failed attempt, doubled each time up to [`LONGEST_WAIT`].
const FIRST_WAIT: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(15 * 60);

/// The program's side: read the count, stop the watching.
#[derive(Clone, Debug)]
pub struct UnseenHandle {
    stop: Arc<watch::Sender<bool>>,
    wake: Arc<Notify>,
    count: watch::Receiver<Option<u32>>,
}

impl UnseenHandle {
    /// The last unread count the server reported, if any yet.
    pub fn count(&self) -> Option<u32> {
        *self.count.borrow()
    }
    /// Ask again now.
    pub fn wake(&self) {
        self.wake.notify_one();
    }
    pub fn stop(&self) {
        let _ = self.stop.send(true);
    }
    /// Lets the program notice a change without polling.
    pub fn subscribe(&self) -> watch::Receiver<Option<u32>> {
        self.count.clone()
    }
}

/// The loop's side. Hand to [`run_unseen_watch`].
#[derive(Debug)]
pub struct UnseenLoop {
    stop: watch::Receiver<bool>,
    wake: Arc<Notify>,
    count: watch::Sender<Option<u32>>,
}

pub fn unseen_channel() -> (UnseenHandle, UnseenLoop) {
    let (stop_tx, stop_rx) = watch::channel(false);
    let (count_tx, count_rx) = watch::channel(None);
    let wake = Arc::new(Notify::new());
    (
        UnseenHandle {
            stop: Arc::new(stop_tx),
            wake: wake.clone(),
            count: count_rx,
        },
        UnseenLoop {
            stop: stop_rx,
            wake,
            count: count_tx,
        },
    )
}

impl UnseenLoop {
    fn stopped(&self) -> bool {
        *self.stop.borrow()
    }
    /// Waits for the time to pass or a wake-up. False when told to stop (or the handle is gone).
    async fn pause(&mut self, d: Duration) -> bool {
        let mut stop = self.stop.clone();
        tokio::select! {
            () = tokio::time::sleep(d) => true,
            () = self.wake.notified() => true,
            _ = stop.wait_for(|s| *s) => false,
        }
    }
}

/// Runs until stopped: sign in, ask for the unread count every `every`, repeat. See the module
/// text for what it never does.
pub async fn run_unseen_watch<T: TokenTransport>(
    env: &Env<'_, T>,
    account: &Account,
    mut ctl: UnseenLoop,
    every: Duration,
) {
    let mut wait = FIRST_WAIT;
    // Many accounts locked at the same moment do not all sign in at the same moment: each
    // starts after its own small random wait (at most a 24th of the interval, 5 s by default).
    if !ctl
        .pause(every.mul_f64(crate::retry::random_unit() / 24.0))
        .await
    {
        return;
    }
    while !ctl.stopped() {
        match connect_account(
            account,
            env.secrets,
            env.tokens,
            env.clients,
            env.tls,
            env.timeouts,
        )
        .await
        {
            Ok(mut session) => {
                wait = FIRST_WAIT;
                loop {
                    match session.unseen_count("INBOX").await {
                        Ok(Some(n)) => {
                            ctl.count.send_replace(Some(n));
                        }
                        // The server said nothing useful: keep the last number.
                        Ok(None) => {}
                        // The connection is gone; sign in again below.
                        Err(_) => break,
                    }
                    if !ctl.pause(every).await {
                        session.logout().await;
                        return;
                    }
                }
            }
            Err(e) => {
                // A refused password or certificate does not get better by retrying. A
                // password vault that is not available right now (it can be, while locked)
                // is tried again slowly.
                let retry = e.is_transient() || e.kind == FailureKind::SecretStore;
                if !retry {
                    return;
                }
            }
        }
        if !ctl.pause(wait).await {
            return;
        }
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}

#[cfg(test)]
mod tests;
