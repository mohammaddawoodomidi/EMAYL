//! The program's side of the opt-in "tell me when this is opened" feature (see
//! `mailcore::tracking`): setting up the relay, asking it what happened, and finding what is
//! known about a sent message.

use std::sync::Arc;

use mailcore::store::Followed;
use mailcore::tracking;

use super::Services;
use crate::app::unix_now;

impl Services {
    /// The address of the person's relay, when one is set up.
    pub fn relay_base(&self) -> Option<String> {
        self.store
            .tracking_relay()
            .ok()
            .flatten()
            .map(|r| r.base().to_owned())
    }

    /// Saves the relay's address. The first time a secret is made; later the same secret is
    /// kept, so that messages already sent stay recognised. Returns the tidied address.
    pub fn save_relay(&self, base: &str) -> Result<String, String> {
        let base = tracking::parse_base(base).ok_or_else(|| {
            "That is not a usable address. It must start with https:// and name a website, for example https://emayl-opens.yourname.workers.dev".to_owned()
        })?;
        let secret = match self.store.tracking_relay().map_err(|e| e.to_string())? {
            Some(_) => self.relay_secret_bytes()?,
            None => tracking::new_secret()
                .ok_or_else(|| "A secret could not be made on this computer.".to_owned())?,
        };
        self.store
            .set_tracking_relay(&base, &secret)
            .map_err(|e| e.to_string())?;
        Ok(base)
    }

    fn relay_secret_bytes(&self) -> Result<zeroize::Zeroizing<[u8; 32]>, String> {
        // `Relay` keeps its secret private; the text form is read back from the store instead.
        self.store
            .tracking_secret()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "No relay is set up.".to_owned())
    }

    /// The secret as text, to copy into the relay's settings.
    pub fn relay_secret_text(&self) -> Result<String, String> {
        let s = self.relay_secret_bytes()?;
        Ok(tracking::secret_text(&s))
    }

    pub fn remove_relay(&self) -> Result<(), String> {
        self.store.clear_tracking().map_err(|e| e.to_string())
    }

    /// Asks the relay about the messages being followed. Returns how many have news worth
    /// telling the person about. Quiet when nothing is set up or the relay cannot be reached.
    pub async fn poll_tracking(self: Arc<Self>) -> u32 {
        let me = Arc::clone(&self);
        let prepared = crate::app::blocking(move || {
            let relay = me.store.tracking_relay().ok().flatten()?;
            let tokens = me.store.tokens_to_follow(unix_now()).ok()?;
            (!tokens.is_empty()).then_some((relay, tokens))
        })
        .await
        .flatten();
        let Some((relay, tokens)) = prepared else {
            return 0;
        };
        let Ok(http) = mailcore::oauth::HttpTransport::new() else {
            return 0;
        };
        let opened = tracking::fetch_opens(&http, &relay, &tokens).await;
        if opened.is_empty() {
            return 0;
        }
        crate::app::blocking(move || self.store.record_opens(&opened, unix_now()).unwrap_or(0))
            .await
            .unwrap_or(0)
    }

    /// What is known about a sent message, given its row in the list. Blocking.
    pub fn followed_message(&self, message_db_id: i64) -> Option<Followed> {
        let m = self.store.message(message_db_id).ok().flatten()?;
        let key = m.message_id?;
        self.store.followed_by_key(&m.account, &key).ok().flatten()
    }
}
