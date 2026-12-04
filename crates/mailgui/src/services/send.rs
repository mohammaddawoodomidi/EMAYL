//! Writing and sending: drafts, the outbox, the background sender, and reading
//! attachments out of received messages.

use std::sync::{Arc, Weak};
use std::time::Duration;

use mailcore::compose::{
    Attachment, ComposeError, MAX_ATTACHMENT_BYTES, Mailbox, OutgoingMessage, compose,
};
use mailcore::drafts::{Draft, DraftSummary};
use mailcore::outbox::OutboxItem;
use mailcore::render::{self, AttachmentData, RenderOptions, RenderedMessage};
use mailcore::sender::{self, wants_sent_copy};

use super::{Services, lock};

/// How often the sender looks for work when nobody wakes it.
const SEND_POLL: Duration = Duration::from_secs(15);
/// Finished messages are listed for this long.
const KEEP_FINISHED_SECS: i64 = 3 * 24 * 3600;

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// A sentence a person can act on.
pub fn describe_compose_error(e: &ComposeError) -> String {
    match e {
        ComposeError::NoRecipients => "Add at least one recipient.".to_owned(),
        ComposeError::TooManyRecipients => "There are too many recipients.".to_owned(),
        ComposeError::TooManyAttachments => "There are too many attachments.".to_owned(),
        ComposeError::AttachmentsTooLarge => format!(
            "The attachments are too large. Most mail providers accept about {} MB in total; remove a file or send it through a file-sharing link instead.",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        ),
        ComposeError::BodyTooLarge => "The message text is too long.".to_owned(),
        ComposeError::Invalid { field, reason } => format!("The {field} {reason}."),
        ComposeError::Encoding => "The message could not be prepared for sending.".to_owned(),
    }
}

/// A read-receipt request is only ever shown for mail that arrived in an ordinary folder: never
/// for Spam (answering would tell a spammer that the address is alive), nor for your own mail.
fn folder_allows_receipt(store: &mailcore::store::Store, m: &mailcore::store::MessageRow) -> bool {
    use mailcore::imap::FolderRole;
    store
        .folders(&m.account)
        .ok()
        .and_then(|rows| rows.into_iter().find(|f| f.id == m.folder_id))
        .is_some_and(|f| {
            !matches!(
                f.role,
                FolderRole::Sent | FolderRole::Drafts | FolderRole::Junk | FolderRole::Trash
            )
        })
}

/// Removes the receipt request from a rendered message when it must not be asked about: it was
/// answered before, the message is in Spam or your own mail, or it has no id to remember it by.
pub(crate) fn drop_unwanted_receipt_request(
    store: &mailcore::store::Store,
    message_db_id: i64,
    rendered: &mut RenderedMessage,
) {
    if rendered.headers.receipt_request.is_none() {
        return;
    }
    let keep = store
        .message(message_db_id)
        .ok()
        .flatten()
        .is_some_and(|m| {
            folder_allows_receipt(store, &m)
                && m.message_id
                    .as_deref()
                    .is_some_and(|id| !store.receipt_answered(&m.account, id).unwrap_or(true))
        });
    if !keep {
        rendered.headers.receipt_request = None;
    }
}

impl Services {
    /// Answers (`send`) or declines a read-receipt request of a received message and remembers
    /// the choice. Nothing is sent unless the person pressed "Send receipt". Blocking.
    pub fn answer_receipt(&self, message_db_id: i64, send: bool) -> Result<String, String> {
        let gone = || "That message is no longer there.".to_owned();
        let m = self
            .store
            .message(message_db_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(gone)?;
        // What is remembered is the store's own (scrambled) form of the message id; the receipt
        // itself carries the real one from the message's headers.
        let original_id = m
            .message_id
            .clone()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| "This message cannot be answered with a receipt.".to_owned())?;
        if !folder_allows_receipt(&self.store, &m) {
            return Err(
                "A receipt is not sent for mail in Spam, Trash or your own mail.".to_owned(),
            );
        }
        if !send {
            self.store
                .mark_receipt_answered(&m.account, &original_id, unix_now())
                .map_err(|e| e.to_string())?;
            return Ok("No receipt will be sent.".to_owned());
        }
        let account = self
            .account(&m.account)
            .ok_or_else(|| "This account no longer exists.".to_owned())?;
        let raw = self
            .store
            .body(message_db_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Open the message first so that it can be answered.".to_owned())?;
        let rendered = render::render(&raw, &RenderOptions::default())
            .map_err(|_| "This message cannot be read.".to_owned())?;
        let request = rendered
            .headers
            .receipt_request
            .ok_or_else(|| "This message does not ask for a receipt.".to_owned())?;
        let now = unix_now();
        let composed = mailcore::receipts::build_receipt(
            &Mailbox {
                name: account.display_name.clone(),
                address: account.email.clone(),
            },
            &request,
            rendered.headers.message_id.as_deref(),
            &m.subject,
            now,
        )
        .map_err(|e| describe_compose_error(&e))?;
        // No copy for the Sent folder: a receipt is not a message the person wrote.
        self.outbox
            .enqueue(&account.id, &composed, now, false)
            .map_err(|e| format!("The receipt could not be saved for sending: {e}."))?;
        self.store
            .mark_receipt_answered(&m.account, &original_id, now)
            .map_err(|e| e.to_string())?;
        self.refresh_outbox();
        self.wake_sender();
        Ok("The receipt is on its way.".to_owned())
    }

    /// The current list for the Outbox screen. The first value changes whenever the list does.
    pub fn outbox_snapshot(&self) -> (u64, Vec<OutboxItem>) {
        lock(&self.outbox_view).clone()
    }

    /// Reads the outbox from disk into the list the window shows.
    pub fn refresh_outbox(&self) {
        let Ok(listing) = self.outbox.list() else {
            return;
        };
        let mut g = lock(&self.outbox_view);
        if g.1 != listing.items {
            g.0 += 1;
            g.1 = listing.items;
        }
    }

    pub fn wake_sender(&self) {
        self.send_wake.notify_one();
    }

    /// Starts the background loop that delivers queued messages. It holds the
    /// program's services only while it works, so it ends when they are dropped.
    pub fn start_sender(self: &Arc<Self>) {
        let weak: Weak<Self> = Arc::downgrade(self);
        let wake = Arc::clone(&self.send_wake);
        drop(self.worker.run(move || async move {
            loop {
                let Some(me) = weak.upgrade() else {
                    return;
                };
                me.send_pass().await;
                drop(me);
                tokio::select! {
                    () = wake.notified() => {}
                    () = tokio::time::sleep(SEND_POLL) => {}
                }
            }
        }));
    }

    async fn send_pass(&self) {
        // While locked the queued messages cannot be read; sending waits for the unlock.
        if !self.store.is_unlocked() {
            return;
        }
        let now = unix_now();
        let accounts = self.accounts();
        let env = self.env();
        if let Err(e) = sender::process_due(&env, &accounts, &self.outbox, now).await {
            tracing::warn!("sending pass failed: {e}");
        }
        for a in &accounts {
            if let Err(e) = sender::save_sent_copies(&env, a, &self.outbox, now).await {
                tracing::warn!("saving sent copies failed: {e}");
            }
        }
        let _ = self.outbox.purge_delivered();
        let _ = self.outbox.purge_finished(now, KEEP_FINISHED_SECS);
        self.refresh_outbox();
    }

    /// Prepares the message and writes it to the outbox (disk first, network later).
    /// Blocking: call from a background task.
    pub fn queue_message(
        &self,
        account_id: &str,
        mut msg: OutgoingMessage,
        delay_secs: u32,
    ) -> Result<OutboxItem, String> {
        let account = self
            .account(account_id)
            .ok_or_else(|| "This account no longer exists.".to_owned())?;
        msg.from = Some(Mailbox {
            name: account.display_name.clone(),
            address: account.email.clone(),
        });
        let now = unix_now();
        // Open notice (only when the writer switched it on for this message): the picture and the
        // sentence that tells the reader about it are added to an HTML part.
        let mut token = None;
        if msg.track_opens {
            let relay = self
                .store
                .tracking_relay()
                .ok()
                .flatten()
                .ok_or_else(|| {
                    "“Tell me when it is opened” is on for this message, but no relay is set up. Switch it off in the writing window, or set it up in Settings.".to_owned()
                })?;
            let t = relay
                .new_token()
                .ok_or_else(|| "A secret number could not be made on this computer.".to_owned())?;
            msg.html = Some(mailcore::tracking::tracked_html(
                &msg.text,
                &relay.pixel_url(&t),
            ));
            token = Some(t);
        }
        let composed = compose(&msg, now).map_err(|e| describe_compose_error(&e))?;
        let item = self
            .outbox
            .enqueue_after(&account.id, &composed, now, wants_sent_copy(&account), delay_secs)
            .map_err(|e| {
                format!("The message could not be saved for sending: {e}. Check that the disk is not full.")
            })?;
        if let Some(t) = &token {
            // A failure here only means the opening cannot be shown later; the message still goes.
            if let Err(e) =
                self.store
                    .follow_message(account.id.as_str(), &composed.message_id, t, now)
            {
                tracing::warn!("could not note a tracked message: {e}");
            }
        }
        self.refresh_outbox();
        self.wake_sender();
        // The people written to go into the address book (what the address fields offer). A
        // failure here must never hold back the message.
        let people: Vec<mailcore::store::ContactNote> = msg
            .to
            .iter()
            .chain(&msg.cc)
            .chain(&msg.bcc)
            .map(|m| mailcore::store::ContactNote {
                email: m.address.to_string(),
                name: m.name.clone(),
                sent: true,
                at: now,
                times: 1,
            })
            .collect();
        let _ = self.store.note_contacts(account.id.as_str(), &people);
        if delay_secs > 0 {
            // The sending loop only checks now and then; wake it when the time has come.
            let wake = Arc::clone(&self.send_wake);
            let wait = std::time::Duration::from_secs(u64::from(delay_secs.min(300)) + 1);
            drop(self.worker.run(move || async move {
                tokio::time::sleep(wait).await;
                wake.notify_one();
            }));
        }
        Ok(item)
    }

    /// Tries again right now (blocking).
    pub fn retry_outbox(&self, id: &str) -> Result<(), String> {
        self.outbox
            .retry_now(id, unix_now())
            .map_err(|e| e.to_string())?;
        self.refresh_outbox();
        self.wake_sender();
        Ok(())
    }

    /// Takes a message back out of the queue (blocking). Returns its text so the
    /// person can edit it again.
    pub fn cancel_outbox(&self, id: &str) -> Result<(), String> {
        self.outbox.cancel(id).map_err(|e| e.to_string())?;
        self.refresh_outbox();
        Ok(())
    }

    /// Removes a finished entry from the list (blocking).
    pub fn forget_outbox(&self, id: &str) -> Result<(), String> {
        self.outbox.forget(id).map_err(|e| e.to_string())?;
        self.refresh_outbox();
        Ok(())
    }

    /// Re-queues what was parked for this account after its password was fixed.
    pub fn retry_account_outbox(&self, account_id: &str) {
        if let Some(a) = self.account(account_id)
            && self.outbox.retry_account(&a.id, unix_now()).unwrap_or(0) > 0
        {
            self.refresh_outbox();
            self.wake_sender();
        }
    }

    // ---- drafts (all blocking) ------------------------------------------

    pub fn new_draft_id() -> String {
        mailcore::drafts::Drafts::new_draft_id()
    }

    pub fn save_draft(
        &self,
        id: Option<&str>,
        account_id: Option<&str>,
        msg: &OutgoingMessage,
    ) -> Result<String, String> {
        let account = account_id.and_then(|a| self.account(a)).map(|a| a.id);
        self.drafts
            .save(id, account.as_ref(), msg, unix_now())
            .map_err(|e| format!("The draft could not be saved: {e}"))
    }

    pub fn load_draft(&self, id: &str) -> Result<Draft, String> {
        self.drafts
            .load(id)
            .map_err(|e| format!("The draft could not be opened: {e}"))
    }

    pub fn list_drafts(&self) -> Vec<DraftSummary> {
        self.drafts.list().unwrap_or_default()
    }

    pub fn delete_draft(&self, id: &str) {
        if let Err(e) = self.drafts.delete(id) {
            tracing::warn!("could not delete a draft: {e}");
        }
    }

    // ---- attachments of received messages --------------------------------

    /// The bytes of one attachment (downloads the message first if needed).
    pub fn read_attachment(
        self: &Arc<Self>,
        message_id: i64,
        index: usize,
    ) -> impl std::future::Future<Output = Result<AttachmentData, String>> + Send + use<> {
        let me = Arc::clone(self);
        let job = self.worker.run(move || async move {
            let raw = me
                .raw_message(message_id)
                .await
                .map_err(super::describe_sync_error)?;
            tokio::task::spawn_blocking(move || {
                render::extract_attachment(&raw, index).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())?
        });
        async move {
            job.await
                .unwrap_or_else(|| Err("The mail engine stopped unexpectedly.".to_owned()))
        }
    }

    /// Every attachment of a message, for forwarding. Returns what fits within the
    /// size limit and how many were left out.
    pub fn forward_attachments(
        self: &Arc<Self>,
        message_id: i64,
    ) -> impl std::future::Future<Output = Result<(Vec<Attachment>, usize), String>> + Send + use<>
    {
        let me = Arc::clone(self);
        let job = self.worker.run(move || async move {
            let raw = me
                .raw_message(message_id)
                .await
                .map_err(super::describe_sync_error)?;
            tokio::task::spawn_blocking(move || collect_attachments(&raw))
                .await
                .map_err(|e| e.to_string())
        });
        async move {
            job.await
                .unwrap_or_else(|| Err("The mail engine stopped unexpectedly.".to_owned()))
        }
    }
}

/// Pulls the attachments out of a raw message, stopping before the total gets too big.
pub fn collect_attachments(raw: &[u8]) -> (Vec<Attachment>, usize) {
    let Ok(rendered) = render::render(raw, &RenderOptions::default()) else {
        return (Vec::new(), 0);
    };
    let mut kept = Vec::new();
    let mut total = 0usize;
    let mut skipped = 0usize;
    for info in &rendered.attachments {
        if total + info.size > MAX_ATTACHMENT_BYTES {
            skipped += 1;
            continue;
        }
        match render::extract_attachment(raw, info.index) {
            Ok(a) => {
                total += a.data.len();
                kept.push(Attachment {
                    filename: a.filename,
                    content_type: a.content_type,
                    data: a.data,
                });
            }
            Err(_) => skipped += 1,
        }
    }
    (kept, skipped)
}
