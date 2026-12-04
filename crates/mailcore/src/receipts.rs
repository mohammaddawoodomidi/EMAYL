//! Read receipts (RFC 8098), the standard and consent-based way to learn that a message was
//! opened.
//!
//! * A sender may ask for a receipt (`Disposition-Notification-To`). The request is only a
//!   request: the program that reads the message decides, and EMAYL never answers by itself. It
//!   shows who asked and lets the person choose **Send receipt** or **Ignore**.
//! * The answer is an ordinary message (`multipart/report`) saying "displayed". It says nothing
//!   about whether anything was *read*, and nothing is sent if the person does not agree.
//!
//! There is no hidden picture, link or other trick here: that would be tracking of people who did
//! not agree to it, and is not part of this program.

use mail_builder::MessageBuilder;
use mail_builder::headers::address::Address;
use mail_builder::headers::content_type::ContentType;
use mail_builder::mime::MimePart;
use mailparse::{MailAddr, MailHeaderMap, ParsedMail, addrparse};

use crate::compose::{ComposeError, ComposedMessage, Mailbox, crlf};
use crate::email::EmailAddress;
use crate::textsafe::clean_line;

/// Somebody asked to be told that this message was opened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReceiptRequest {
    /// Where the receipt would go (one valid address).
    pub address: String,
    /// The address is on a different site from the message's sender. Worth a warning: a receipt
    /// then tells a third party that you opened the message.
    pub differs_from_sender: bool,
}

/// What a received receipt says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptReport {
    /// Who the receipt is from (the recipient's address, as they reported it).
    pub recipient: String,
    /// The Message-ID of your message (without angle brackets), when given.
    pub original_message_id: Option<String>,
    /// What the recipient's program says happened.
    pub action: ReceiptAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiptAction {
    /// The message was shown on screen.
    Displayed,
    /// The message was deleted without being shown.
    Deleted,
    /// Something else (the program's own word, cleaned).
    Other(String),
}

fn site_of(address: &str) -> String {
    address
        .rsplit_once('@')
        .map_or("", |(_, d)| d)
        .trim()
        .to_ascii_lowercase()
}

/// Reads a `Disposition-Notification-To` value. Anything that is not exactly one plain address
/// is refused (a list, a group or a malformed value must never cause a receipt to be sent).
pub fn parse_request(value: &str, sender: Option<&str>) -> Option<ReceiptRequest> {
    if value.len() > 1000 || value.chars().any(char::is_control) {
        return None;
    }
    let list = addrparse(value).ok()?;
    let [MailAddr::Single(one)] = &list[..] else {
        return None;
    };
    let address = EmailAddress::parse(&one.addr).ok()?.to_string();
    let differs = sender.is_none_or(|s| {
        let (a, b) = (site_of(&address), site_of(s));
        !(a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}")))
    });
    Some(ReceiptRequest {
        address,
        differs_from_sender: differs,
    })
}

/// If this message is itself a read receipt, what it says.
pub fn parse_report(root: &ParsedMail<'_>) -> Option<ReceiptReport> {
    let ct = &root.ctype;
    if !ct.mimetype.eq_ignore_ascii_case("multipart/report")
        || !ct
            .params
            .get("report-type")
            .is_some_and(|t| t.eq_ignore_ascii_case("disposition-notification"))
    {
        return None;
    }
    let part = root.subparts.iter().find(|p| {
        p.ctype
            .mimetype
            .eq_ignore_ascii_case("message/disposition-notification")
    })?;
    let body = part.get_body_raw().ok()?;
    if body.len() > 16 * 1024 {
        return None;
    }
    let (fields, _) = mailparse::parse_headers(&body).ok()?;
    let field = |name: &str| fields.get_first_value(name);
    let recipient = field("Final-Recipient")
        .map(|v| v.rsplit(';').next().unwrap_or("").trim().to_owned())
        .or_else(|| field("Original-Recipient"))
        .map(|v| clean_line(&v, 200))
        .filter(|v| !v.is_empty())?;
    let original_message_id = field("Original-Message-ID")
        .map(|v| v.trim().trim_matches(['<', '>']).to_owned())
        .filter(|v| !v.is_empty() && v.len() <= 255)
        .map(|v| clean_line(&v, 255));
    let disposition = field("Disposition").unwrap_or_default();
    // "manual-action/MDN-sent-manually; displayed"  (or "...; displayed/error")
    let kind = disposition
        .rsplit(';')
        .next()
        .unwrap_or("")
        .split(['/', ','])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let action = match kind.as_str() {
        "displayed" => ReceiptAction::Displayed,
        "deleted" => ReceiptAction::Deleted,
        other => ReceiptAction::Other(clean_line(other, 30)),
    };
    Some(ReceiptReport {
        recipient,
        original_message_id,
        action,
    })
}

/// The receipt for a message the person agreed to answer. `reader` is the account that received
/// the message; `original_message_id` is the Message-ID of the received message (without angle
/// brackets). Nothing about the reader's computer or program is included.
pub fn build_receipt(
    reader: &Mailbox,
    request: &ReceiptRequest,
    original_message_id: Option<&str>,
    original_subject: &str,
    now: i64,
) -> Result<ComposedMessage, ComposeError> {
    let to = EmailAddress::parse(&request.address).map_err(|_| ComposeError::Encoding)?;
    let subject = format!("Read: {}", clean_line(original_subject, 200));
    let id = {
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw).map_err(|_| ComposeError::Encoding)?;
        let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        format!("{hex}@{}", reader.address.domain())
    };
    let human = format!(
        "This is a receipt for the message you sent to {}, with the subject \"{}\".\r\n\
         The message was displayed on the recipient's computer. This does not prove that the \
         person read or understood it.\r\n",
        reader.address,
        clean_line(original_subject, 200)
    );
    let mut fields = format!("Final-Recipient: rfc822; {}\r\n", reader.address);
    if let Some(m) = original_message_id.filter(|m| {
        !m.is_empty()
            && m.len() <= 255
            && !m
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '<' || c == '>')
    }) {
        fields.push_str(&format!("Original-Message-ID: <{m}>\r\n"));
    }
    fields.push_str("Disposition: manual-action/MDN-sent-manually; displayed\r\n");

    let report = MimePart::new(
        ContentType::new("multipart/report").attribute("report-type", "disposition-notification"),
        vec![
            MimePart::new("text/plain", human),
            MimePart::new("message/disposition-notification", fields),
        ],
    );
    let mut b = MessageBuilder::new()
        .message_id(id.clone())
        .date(now)
        .from(Address::new_address(
            (!reader.name.is_empty()).then(|| reader.name.clone()),
            reader.address.to_string(),
        ))
        .to(Address::new_address(None::<String>, to.to_string()))
        .subject(subject.clone())
        .body(report);
    if let Some(m) = original_message_id {
        b = b.in_reply_to(m.to_owned());
    }
    let bytes = b.write_to_vec().map_err(|_| ComposeError::Encoding)?;
    Ok(ComposedMessage {
        message_id: id,
        bytes: crlf(&bytes),
        from: reader.address.clone(),
        recipients: vec![to],
        subject,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn mb(name: &str, addr: &str) -> Mailbox {
        Mailbox {
            name: name.into(),
            address: EmailAddress::parse(addr).unwrap(),
        }
    }

    #[test]
    fn only_one_plain_address_is_accepted_as_a_receipt_request() {
        let ok = parse_request("Maria <maria@acme.io>", Some("maria@acme.io")).unwrap();
        assert_eq!(ok.address, "maria@acme.io");
        assert!(!ok.differs_from_sender);
        let other = parse_request("tracker@elsewhere.net", Some("maria@acme.io")).unwrap();
        assert!(other.differs_from_sender, "another site is flagged");
        let sub = parse_request("a@mail.acme.io", Some("maria@acme.io")).unwrap();
        assert!(
            !sub.differs_from_sender,
            "a sub-domain of the same site is not"
        );
        for bad in [
            "",
            "a@x.org, b@y.org",
            "undisclosed: a@x.org;",
            "not an address",
            "a@x.org\r\nBcc: evil@y.org",
        ] {
            assert!(parse_request(bad, None).is_none(), "{bad:?}");
        }
        assert!(parse_request(&"a".repeat(2000), None).is_none());
    }

    #[test]
    fn a_receipt_is_a_standard_report_and_can_be_read_back() {
        let c = build_receipt(
            &mb("Bob", "bob@example.org"),
            &ReceiptRequest {
                address: "alice@example.com".into(),
                differs_from_sender: false,
            },
            Some("orig-123@example.com"),
            "Plans for Friday",
            1_794_909_600,
        )
        .unwrap();
        assert_eq!(c.recipients.len(), 1);
        assert_eq!(c.recipients[0].to_string(), "alice@example.com");
        let text = String::from_utf8_lossy(&c.bytes).to_string();
        assert!(
            text.contains("report-type=\"disposition-notification\"")
                || text.contains("report-type=disposition-notification"),
            "{text}"
        );
        assert!(text.contains("Subject: Read: Plans for Friday"), "{text}");
        for banned in ["x-mailer", "user-agent", "x-originating-ip", "emayl"] {
            assert!(!text.to_lowercase().contains(banned), "{banned}");
        }
        let parsed = mailparse::parse_mail(&c.bytes).unwrap();
        let report = parse_report(&parsed).expect("it is recognised as a receipt");
        assert_eq!(report.recipient, "bob@example.org");
        assert_eq!(
            report.original_message_id.as_deref(),
            Some("orig-123@example.com")
        );
        assert_eq!(report.action, ReceiptAction::Displayed);
        assert!(!text.contains("\n\n\r"), "line endings are CRLF only");
    }

    #[test]
    fn ordinary_mail_is_not_taken_for_a_receipt_and_hostile_values_are_bounded() {
        let plain = mailparse::parse_mail(b"Subject: hi\r\n\r\nhello").unwrap();
        assert!(parse_report(&plain).is_none());
        let fake = b"Content-Type: multipart/report; report-type=disposition-notification; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nx\r\n--b\r\nContent-Type: message/disposition-notification\r\n\r\nFinal-Recipient: rfc822; \x07bob@x.org\r\nDisposition: automatic-action/MDN-sent-automatically; deleted\r\n\r\n--b--\r\n";
        let r = parse_report(&mailparse::parse_mail(fake).unwrap()).unwrap();
        assert_eq!(r.action, ReceiptAction::Deleted);
        assert!(!r.recipient.chars().any(char::is_control));
        let weird = b"Content-Type: multipart/report; report-type=disposition-notification; boundary=b\r\n\r\n--b\r\nContent-Type: message/disposition-notification\r\n\r\nFinal-Recipient: rfc822; a@b.org\r\nDisposition: x; flubbed/error\r\n\r\n--b--\r\n";
        let r = parse_report(&mailparse::parse_mail(weird).unwrap()).unwrap();
        assert_eq!(r.action, ReceiptAction::Other("flubbed".into()));
    }
}
