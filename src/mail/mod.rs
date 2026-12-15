//! Gmail inbox through the Google Workspace CLI (`gws`).
//!
//! Nothing runs while the Mail tab is closed. When opened, `gws.exe` is run on
//! background threads (`net::spawn`) with `CREATE_NO_WINDOW`; results arrive on
//! the UI thread via `AppEvent::Mail`.

pub mod gws;
pub mod panel;
pub mod parse;

use std::fmt;

/// The user's RSVP response to a calendar invitation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RsvpStatus {
    Accepted,
    Tentative,
    Declined,
    NeedsAction,
}

impl RsvpStatus {
    pub fn as_api(self) -> &'static str {
        match self {
            RsvpStatus::Accepted => "accepted",
            RsvpStatus::Tentative => "tentative",
            RsvpStatus::Declined => "declined",
            RsvpStatus::NeedsAction => "needsAction",
        }
    }

    pub fn from_api(s: &str) -> Option<Self> {
        match s {
            "accepted" => Some(RsvpStatus::Accepted),
            "tentative" => Some(RsvpStatus::Tentative),
            "declined" => Some(RsvpStatus::Declined),
            "needsAction" => Some(RsvpStatus::NeedsAction),
            _ => None,
        }
    }
}

/// Calendar invitation details attached to a message.
#[derive(Clone, PartialEq, Eq)]
pub struct InviteInfo {
    /// Event UID from the inline `text/calendar` part or `.ics` attachment.
    pub ics_uid: Option<String>,
    /// Attachment id if the `.ics` payload was not inlined in `messages.get`.
    pub ics_attachment_id: Option<String>,
    /// Google Calendar event id, once looked up via `calendar events list`.
    pub event_id: Option<String>,
    /// The user's own `responseStatus`, once known.
    pub response: Option<RsvpStatus>,
    /// True while an RSVP update is in flight.
    pub busy: bool,
}

impl fmt::Debug for InviteInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InviteInfo")
            .field("has_uid", &self.ics_uid.is_some())
            .field("has_event_id", &self.event_id.is_some())
            .field("response", &self.response)
            .field("busy", &self.busy)
            .finish()
    }
}

/// One inbox message shown in the Mail tab.
#[derive(Clone, PartialEq, Eq)]
pub struct MailMessage {
    pub id: String,
    pub thread_id: String,
    pub from: String,
    pub subject: String,
    /// Epoch milliseconds (`internalDate` or parsed `Date` header).
    pub date_ms: i64,
    pub unread: bool,
    pub invite: Option<InviteInfo>,
}

/// Never logs sender, subject, addresses, or content.
impl fmt::Debug for MailMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MailMessage")
            .field("id", &self.id)
            .field("unread", &self.unread)
            .field("invite", &self.invite)
            .finish()
    }
}

/// User-facing error category for Mail; each maps to one short sentence.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MailError {
    /// `gws.exe` was not found in config or on `PATH`.
    NotFound,
    /// `gws` reported missing or expired authentication.
    NotSignedIn,
    /// Any other failure talking to Gmail or Google Calendar.
    Failed,
}

impl MailError {
    pub fn key(self) -> &'static str {
        match self {
            MailError::NotFound => k!("Install gws to see your mail."),
            MailError::NotSignedIn => k!("Run gws auth login to sign in."),
            MailError::Failed => k!("Couldn't reach Gmail."),
        }
    }
}

/// Optimistic row action that may need to be rolled back on failure.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RowAction {
    Archive,
    Delete,
}

/// Background results delivered to `MailPanel` via `AppEvent::Mail`.
pub enum MailNews {
    Inbox {
        run: u64,
        result: Result<Vec<MailMessage>, MailError>,
    },
    InviteStatus {
        run: u64,
        msg_id: String,
        ics_uid: Option<String>,
        event_id: Option<String>,
        response: Option<RsvpStatus>,
    },
    ActionDone {
        msg_id: String,
        kind: RowAction,
        result: Result<(), MailError>,
    },
    RsvpDone {
        msg_id: String,
        status: RsvpStatus,
        event_id: Option<String>,
        result: Result<(), MailError>,
    },
}

impl fmt::Debug for MailNews {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MailNews::Inbox { run, result } => f
                .debug_struct("Inbox")
                .field("run", run)
                .field("count", &result.as_ref().map(Vec::len))
                .finish(),
            MailNews::InviteStatus { run, msg_id, response, .. } => f
                .debug_struct("InviteStatus")
                .field("run", run)
                .field("msg_id", msg_id)
                .field("response", response)
                .finish(),
            MailNews::ActionDone { msg_id, kind, result } => f
                .debug_struct("ActionDone")
                .field("msg_id", msg_id)
                .field("kind", kind)
                .field("ok", &result.is_ok())
                .finish(),
            MailNews::RsvpDone { msg_id, status, result, .. } => f
                .debug_struct("RsvpDone")
                .field("msg_id", msg_id)
                .field("status", status)
                .field("ok", &result.is_ok())
                .finish(),
        }
    }
}
