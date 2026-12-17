//! The Mail tab: Gmail inbox via `gws` with quick actions (Archive, Delete,
//! Open) and RSVP (Yes / Maybe / No) for calendar invitations.
//!
//! One background loop fetches at start and every 3 minutes, whether the tab is
//! open or closed, so the inbox is there when the tab opens. It ends when the
//! tab is switched off (`Drop`).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use super::gws::{self, find_gws};
use super::parse::{gmail_thread_url, short_date_local};
use super::{InviteInfo, MailError, MailMessage, MailNews, RowAction, RsvpStatus};
use crate::config::{MailCfg, Rgba};
use crate::controls::system;
use crate::events::{AppEvent, EventSender};
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::net;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const HEAD_H: f32 = 24.0;
const HEAD_GAP: f32 = 6.0;
const ROW_H: f32 = 44.0;
const INVITE_EXTRA_H: f32 = 26.0;
const ROW_GAP: f32 = 4.0;
const CARD_RADIUS: f32 = 10.0;
const BTN_SIZE: f32 = 26.0;
const BTN_GAP: f32 = 3.0;
const WHEEL_STEP: f32 = 44.0;
/// How often the inbox is fetched, with the tab open or closed.
const REFRESH_EVERY: Duration = Duration::from_secs(180);

const DANGER: Rgba = Rgba(0xFF, 0x6B, 0x62, 0xFF);
const GREEN: Rgba = Rgba(0x34, 0xC7, 0x59, 0xFF);
const AMBER: Rgba = Rgba(0xFF, 0xB3, 0x40, 0xFF);

const GLYPH_MAIL: char = '\u{E715}';
const GLYPH_REFRESH: char = '\u{E72C}';
const GLYPH_ARCHIVE: char = '\u{E7B8}';
const GLYPH_DELETE: char = '\u{E74D}';
const GLYPH_OPEN: char = '\u{E8A7}';
const GLYPH_CALENDAR: char = '\u{E787}';

#[derive(Clone, Debug, PartialEq)]
pub enum MailAction {
    Refresh,
    Open(String),
    Archive(String),
    Delete(String),
    Rsvp(String, RsvpStatus),
}

enum WorkerCmd {
    Refresh,
    RsvpUpdated { msg_id: String, status: RsvpStatus, event_id: Option<String> },
    Stop,
}

struct CachedMsg {
    msg: MailMessage,
    /// True once `lookup_invite` has run (or an RSVP succeeded) for this message.
    invite_checked: bool,
}

fn apply_rsvp_to_cache(cache: &mut HashMap<String, CachedMsg>, msg_id: &str, status: RsvpStatus, event_id: Option<&str>) {
    let Some(entry) = cache.get_mut(msg_id) else { return };
    if let Some(inv) = entry.msg.invite.as_mut() {
        inv.response = Some(status);
        if let Some(ev) = event_id {
            inv.event_id = Some(ev.to_string());
        }
        entry.invite_checked = true;
    }
}

struct Worker {
    cmd: Sender<WorkerCmd>,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct MailPanel {
    messages: Vec<MailMessage>,
    /// Rows optimistically removed by Archive/Delete, kept until gws confirms.
    pending_restore: HashMap<String, (usize, MailMessage)>,
    loading: bool,
    loaded_once: bool,
    /// When the inbox last arrived without an error.
    fetched_at: Option<Instant>,
    error: Option<MailError>,
    scroll: f32,
    run: u64,
    worker: Option<Worker>,
    /// Last configured gws path, kept for quick actions.
    gws_cfg: Option<String>,
}

/// Whether opening the tab should fetch at once: the last try failed, or the
/// list is older than a background round (the PC slept).
fn due_on_open(loading: bool, failed: bool, age: Option<Duration>) -> bool {
    !loading && (failed || age.is_none_or(|a| a > REFRESH_EVERY))
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// High-contrast text colour on a bright filled pill.
fn on_fill(c: Rgba) -> Rgba {
    let light = 0.299 * f32::from(c.0) + 0.587 * f32::from(c.1) + 0.114 * f32::from(c.2);
    if light > 140.0 { Rgba(0x10, 0x10, 0x12, 0xFF) } else { Rgba(0xFF, 0xFF, 0xFF, 0xFF) }
}

/// Height of one message card.
pub fn row_height(msg: &MailMessage) -> f32 {
    if msg.invite.is_some() { ROW_H + INVITE_EXTRA_H } else { ROW_H }
}

/// Total height of all rows in the list.
pub fn list_height(messages: &[MailMessage]) -> f32 {
    if messages.is_empty() {
        return 0.0;
    }
    messages.iter().map(row_height).sum::<f32>() + (messages.len() - 1) as f32 * ROW_GAP
}

/// Right-hand quick-action button rectangles (Archive, Delete, Open) inside `card`.
pub fn action_buttons(card: RectF) -> [RectF; 3] {
    let y = card.y + (ROW_H - BTN_SIZE) / 2.0;
    let open = RectF { x: card.x + card.w - 6.0 - BTN_SIZE, y, w: BTN_SIZE, h: BTN_SIZE };
    let delete = RectF { x: open.x - BTN_GAP - BTN_SIZE, y, w: BTN_SIZE, h: BTN_SIZE };
    let archive = RectF { x: delete.x - BTN_GAP - BTN_SIZE, y, w: BTN_SIZE, h: BTN_SIZE };
    [archive, delete, open]
}

impl MailPanel {
    /// Starts fetching at once, so the list is ready before the tab first opens.
    pub fn new(cfg: &MailCfg, tx: EventSender) -> Self {
        let mut p = Self::default();
        p.gws_cfg = cfg.gws.clone();
        p.start_worker(tx, cfg.gws.clone());
        p
    }

    fn stop_worker(&mut self) {
        if let Some(w) = self.worker.take() {
            w.stop.store(true, Ordering::Relaxed);
            let _ = w.cmd.send(WorkerCmd::Stop);
        }
    }

    fn start_worker(&mut self, tx: EventSender, gws_cfg: Option<String>) {
        self.stop_worker();
        self.run = self.run.wrapping_add(1);
        let run = self.run;
        self.loading = true;
        self.error = None;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let (cmd_tx, cmd_rx) = mpsc::channel();
        self.worker = Some(Worker { cmd: cmd_tx, stop });

        net::spawn("mail", move || {
            run_refresh_loop(&tx, &cmd_rx, &stop_bg, run, gws_cfg.as_deref());
        });
    }

    fn request_refresh(&mut self, tx: &EventSender) {
        self.loading = true;
        self.error = None;
        if let Some(w) = &self.worker
            && w.cmd.send(WorkerCmd::Refresh).is_ok()
        {
            return;
        }
        self.start_worker(tx.clone(), self.gws_cfg.clone());
    }

    /// Removes `msg_id` from the list at once, saving it for rollback on error.
    fn take_for_action(&mut self, msg_id: &str) -> Option<MailMessage> {
        let idx = self.messages.iter().position(|m| m.id == msg_id)?;
        let msg = self.messages.remove(idx);
        self.pending_restore.insert(msg.id.clone(), (idx, msg.clone()));
        Some(msg)
    }

    /// Puts a failed row back where it was (unless already restored by a refresh).
    fn restore_failed(&mut self, msg_id: &str, err: MailError) {
        if let Some((idx, msg)) = self.pending_restore.remove(msg_id)
            && !self.messages.iter().any(|m| m.id == msg_id)
        {
            let at = idx.min(self.messages.len());
            self.messages.insert(at, msg);
        }
        self.error = Some(err);
    }

    fn run_row_action(&mut self, msg_id: String, kind: RowAction, tx: EventSender) {
        if self.take_for_action(&msg_id).is_none() {
            return;
        }
        self.error = None;
        let gws_cfg = self.gws_cfg.clone();
        net::spawn("mail-action", move || {
            let result = match find_gws(gws_cfg.as_deref()) {
                None => Err(MailError::NotFound),
                Some(exe) => match kind {
                    RowAction::Archive => gws::archive_message(&exe, &msg_id),
                    RowAction::Delete => gws::trash_message(&exe, &msg_id),
                },
            };
            tx.send(AppEvent::Mail(MailNews::ActionDone { msg_id, kind, result }));
        });
    }

    fn run_rsvp(&mut self, msg_id: String, status: RsvpStatus, tx: EventSender) {
        let Some(msg) = self.messages.iter_mut().find(|m| m.id == msg_id) else { return };
        let Some(inv) = msg.invite.as_mut() else { return };
        if inv.busy {
            return;
        }
        inv.busy = true;
        let ics_uid = inv.ics_uid.clone();
        let att_id = inv.ics_attachment_id.clone();
        self.error = None;
        let gws_cfg = self.gws_cfg.clone();
        net::spawn("mail-rsvp", move || {
            let result = match find_gws(gws_cfg.as_deref()) {
                None => Err(MailError::NotFound),
                Some(exe) => gws::send_rsvp(&exe, &msg_id, ics_uid.as_deref(), att_id.as_deref(), status),
            };
            let (event_id, res) = match result {
                Ok(ev) => (ev, Ok(())),
                Err(e) => (None, Err(e)),
            };
            tx.send(AppEvent::Mail(MailNews::RsvpDone { msg_id, status, event_id, result: res }));
        });
    }

    fn draw_head(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let title_st = TextStyle { size: 13.0, weight: 700, color: theme.text, ..TextStyle::default() };
        let title = tr("Mail");
        let tw = p.text_width(title, &title_st).ceil() + 2.0;
        p.text(title, RectF { w: tw, ..r }, &title_st);

        let refresh_r = RectF { x: r.x + r.w - HEAD_H, y: r.y, w: HEAD_H, h: HEAD_H };
        p.round_rect(refresh_r, HEAD_H / 2.0, faint(theme.text, 0x14));
        p.icon(GLYPH_REFRESH, refresh_r, 11.0, if self.loading { theme.accent } else { theme.subtext });
        hits.push(HitRegion { rect: refresh_r, action: Action::Mail(MailAction::Refresh), drag: false });

        let info_x = r.x + tw + 8.0;
        let info_w = (refresh_r.x - 8.0 - info_x).max(0.0);
        if info_w > 20.0 {
            if let Some(err) = self.error.filter(|_| !self.messages.is_empty()) {
                let st = TextStyle { size: 11.5, color: DANGER, ellipsis: true, ..TextStyle::default() };
                p.text(tr(err.key()), RectF { x: info_x, w: info_w, ..r }, &st);
            } else if !self.messages.is_empty() {
                let unread = self.messages.iter().filter(|m| m.unread).count();
                let summary = if unread > 0 {
                    trf("{} unread", &[&unread])
                } else {
                    self.messages.len().to_string()
                };
                let st = TextStyle { size: 11.5, color: theme.subtext, ellipsis: true, ..TextStyle::default() };
                p.text(&summary, RectF { x: info_x, w: info_w, ..r }, &st);
            }
        }
    }

    fn draw_empty(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let mid = r.y + r.h / 2.0;
        p.icon(GLYPH_MAIL, RectF { y: mid - 44.0, h: 28.0, ..r }, 22.0, theme.subtext);
        let msg = if self.loading && !self.loaded_once {
            tr("Checking Gmail…")
        } else if let Some(err) = self.error {
            tr(err.key())
        } else {
            tr("Inbox is empty")
        };
        let t = TextStyle { size: 13.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
        p.text(msg, RectF { y: mid - 10.0, h: 22.0, ..r }, &t);
        if self.error.is_some() && !self.loading {
            let label = tr("Try again");
            let st = TextStyle { size: 11.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
            let w = (p.text_width(label, &st).ceil() + 24.0).max(80.0);
            let b = RectF { x: r.x + (r.w - w) / 2.0, y: mid + 18.0, w, h: 24.0 };
            p.round_rect(b, b.h / 2.0, faint(theme.text, 0x1C));
            p.text(label, b, &st);
            hits.push(HitRegion { rect: b, action: Action::Mail(MailAction::Refresh), drag: false });
        }
    }

    fn draw_row(&self, p: &mut Painter, card: RectF, list: RectF, msg: &MailMessage, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let bg_alpha = if msg.unread { 0x1A } else { 0x0F };
        p.round_rect(card, CARD_RADIUS, faint(theme.text, bg_alpha));

        // Clip clickable rects to the visible list bounds.
        let clip = |r: RectF| -> Option<RectF> {
            let top = r.y.max(list.y);
            let bot = (r.y + r.h).min(list.y + list.h);
            (bot > top).then_some(RectF { x: r.x, y: top, w: r.w, h: bot - top })
        };

        let [arch_r, del_r, open_r] = action_buttons(card);
        // Clicking the card body opens the thread in Gmail.
        let body_r = RectF { x: card.x, y: card.y, w: arch_r.x - card.x - 2.0, h: ROW_H };
        if let Some(hit) = clip(body_r) {
            hits.push(HitRegion { rect: hit, action: Action::Mail(MailAction::Open(msg.thread_id.clone())), drag: false });
        }

        // Unread accent dot.
        if msg.unread {
            p.circle(card.x + 10.0, card.y + 13.5, 3.0, theme.accent);
        }

        let text_x = card.x + 20.0;
        let text_w = (arch_r.x - text_x - 8.0).max(40.0);

        // Line 1: sender + short date.
        let date = short_date_local(msg.date_ms);
        let date_st = TextStyle { size: 11.0, color: theme.subtext, align: Align::Right, ..TextStyle::default() };
        let date_w = if date.is_empty() { 0.0 } else { p.text_width(&date, &date_st).ceil() + 6.0 };
        let sender_st = TextStyle {
            size: 12.5,
            weight: if msg.unread { 700 } else { 600 },
            color: if msg.unread { theme.text } else { theme.subtext },
            ellipsis: true,
            ..TextStyle::default()
        };
        let sender = if msg.from.is_empty() { tr("Mail") } else { msg.from.as_str() };
        p.text(sender, RectF { x: text_x, y: card.y + 5.0, w: (text_w - date_w).max(20.0), h: 17.0 }, &sender_st);
        if !date.is_empty() {
            p.text(&date, RectF { x: text_x + text_w - date_w, y: card.y + 5.5, w: date_w, h: 16.0 }, &date_st);
        }

        // Line 2: subject.
        let subject = if msg.subject.is_empty() { tr("(no subject)") } else { msg.subject.as_str() };
        let subj_st = TextStyle {
            size: 11.5,
            weight: if msg.unread { 600 } else { 400 },
            color: if msg.unread { theme.text } else { theme.subtext },
            ellipsis: true,
            ..TextStyle::default()
        };
        p.text(subject, RectF { x: text_x, y: card.y + 22.0, w: text_w, h: 17.0 }, &subj_st);

        // Quick action icon buttons: Archive, Delete, Open.
        for (rect, glyph, color, action) in [
            (arch_r, GLYPH_ARCHIVE, theme.subtext, MailAction::Archive(msg.id.clone())),
            (del_r, GLYPH_DELETE, theme.subtext, MailAction::Delete(msg.id.clone())),
            (open_r, GLYPH_OPEN, theme.subtext, MailAction::Open(msg.thread_id.clone())),
        ] {
            p.round_rect(rect, 7.0, faint(theme.text, 0x10));
            p.icon(glyph, rect, 11.5, color);
            if let Some(hit) = clip(rect) {
                hits.push(HitRegion { rect: hit, action: Action::Mail(action), drag: false });
            }
        }

        // Calendar invitation RSVP strip.
        if let Some(inv) = &msg.invite {
            self.draw_rsvp(p, card, list, &msg.id, inv, hits);
        }
    }

    fn draw_rsvp(&self, p: &mut Painter, card: RectF, list: RectF, msg_id: &str, inv: &InviteInfo, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let strip_y = card.y + ROW_H;
        let pill_h = 20.0;
        let mut x = card.x + 18.0;

        p.icon(GLYPH_CALENDAR, RectF { x, y: strip_y, w: 14.0, h: pill_h }, 11.0, theme.accent);
        x += 18.0;

        let tag = tr("Invite");
        let tag_st = TextStyle { size: 11.0, weight: 600, color: theme.subtext, ..TextStyle::default() };
        let tag_w = p.text_width(tag, &tag_st).ceil() + 2.0;
        p.text(tag, RectF { x, y: strip_y, w: tag_w, h: pill_h }, &tag_st);
        x += tag_w + 10.0;

        for (status, label, active_bg) in [
            (RsvpStatus::Accepted, tr("Yes"), GREEN),
            (RsvpStatus::Tentative, tr("Maybe"), AMBER),
            (RsvpStatus::Declined, tr("No"), DANGER),
        ] {
            let active = inv.response == Some(status);
            let fg = if active {
                on_fill(active_bg)
            } else if inv.response.is_some() {
                theme.subtext
            } else {
                theme.text
            };
            let bg = if active { active_bg } else { faint(theme.text, 0x18) };
            let st = TextStyle { size: 11.0, weight: 600, color: fg, align: Align::Center, ..TextStyle::default() };
            let w = (p.text_width(label, &st).ceil() + 18.0).max(40.0);
            let pill = RectF { x, y: strip_y, w, h: pill_h };
            p.round_rect(pill, pill_h / 2.0, bg);
            p.text(label, pill, &st);
            let top = pill.y.max(list.y);
            let bot = (pill.y + pill.h).min(list.y + list.h);
            if bot > top {
                hits.push(HitRegion {
                    rect: RectF { x: pill.x, y: top, w: pill.w, h: bot - top },
                    action: Action::Mail(MailAction::Rsvp(msg_id.to_string(), status)),
                    drag: false,
                });
            }
            x += w + 6.0;
        }

        if inv.busy {
            let st = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
            p.text("…", RectF { x: x + 2.0, y: strip_y, w: 16.0, h: pill_h }, &st);
        }
    }
}

/// Refreshes the worker's in-memory cache using at most two `messages.list`
/// calls (`in:inbox` and `in:inbox is:unread`) plus `messages.get` only for ids
/// not yet cached. Returns the ordered inbox messages and any new invitations
/// that still need a calendar RSVP lookup.
fn refresh_once(
    exe: &PathBuf,
    cache: &mut HashMap<String, CachedMsg>,
    rx: &mpsc::Receiver<WorkerCmd>,
    stop: &AtomicBool,
) -> Result<(Vec<MailMessage>, Vec<(String, Option<String>, Option<String>)>), MailError> {
    let inbox_ids = gws::list_inbox_ids(exe, stop)?;
    if stop.load(Ordering::Relaxed) {
        return Ok((Vec::new(), Vec::new()));
    }
    if inbox_ids.is_empty() {
        cache.clear();
        return Ok((Vec::new(), Vec::new()));
    }
    let unread_list = gws::list_unread_ids(exe, stop)?;
    if stop.load(Ordering::Relaxed) {
        return Ok((Vec::new(), Vec::new()));
    }

    let cached_ids: HashSet<String> = cache.keys().cloned().collect();
    let diff = gws::diff_inbox(&cached_ids, &inbox_ids, &unread_list);
    for id in &diff.gone_ids {
        cache.remove(id);
    }

    let fetched = gws::fetch_messages_by_id(exe, &diff.new_ids, stop)?;
    if stop.load(Ordering::Relaxed) {
        return Ok((Vec::new(), Vec::new()));
    }
    for msg in fetched {
        let id = msg.id.clone();
        cache.insert(id, CachedMsg { msg, invite_checked: false });
    }

    // Apply any RSVP updates that completed while we were fetching.
    while let Ok(cmd) = rx.try_recv() {
        match cmd {
            WorkerCmd::RsvpUpdated { msg_id, status, event_id } => {
                apply_rsvp_to_cache(cache, &msg_id, status, event_id.as_deref());
            }
            WorkerCmd::Stop => {
                stop.store(true, Ordering::Relaxed);
                return Ok((Vec::new(), Vec::new()));
            }
            WorkerCmd::Refresh => {}
        }
    }

    let mut msgs = Vec::with_capacity(inbox_ids.len());
    let mut new_invites = Vec::new();
    for id in &inbox_ids {
        let Some(entry) = cache.get_mut(id) else { continue };
        entry.msg.unread = diff.unread_ids.contains(id);
        if !entry.invite_checked
            && let Some(inv) = &entry.msg.invite
        {
            new_invites.push((id.clone(), inv.ics_uid.clone(), inv.ics_attachment_id.clone()));
        }
        msgs.push(entry.msg.clone());
    }
    Ok((msgs, new_invites))
}

/// Background worker loop, running from `MailPanel::new` until `Drop`.
/// Its cache lives only in memory.
fn run_refresh_loop(tx: &EventSender, rx: &mpsc::Receiver<WorkerCmd>, stop: &AtomicBool, run: u64, gws_cfg: Option<&str>) {
    let mut cache: HashMap<String, CachedMsg> = HashMap::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        // Drain any pending RSVP updates before refreshing.
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                WorkerCmd::RsvpUpdated { msg_id, status, event_id } => {
                    apply_rsvp_to_cache(&mut cache, &msg_id, status, event_id.as_deref());
                }
                WorkerCmd::Stop => return,
                WorkerCmd::Refresh => {}
            }
        }

        let exe: Option<PathBuf> = find_gws(gws_cfg);
        let outcome = match &exe {
            None => Err(MailError::NotFound),
            Some(path) => refresh_once(path, &mut cache, rx, stop),
        };
        if stop.load(Ordering::Relaxed) {
            return;
        }

        let (result, new_invites) = match outcome {
            Ok((msgs, invites)) => (Ok(msgs), invites),
            Err(e) => (Err(e), Vec::new()),
        };

        tx.send(AppEvent::Mail(MailNews::Inbox { run, result }));

        // Resolve current RSVP status only for invitations not yet looked up.
        if let Some(path) = &exe {
            for (msg_id, uid, att_id) in new_invites {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let found = gws::lookup_invite(path, &msg_id, uid.as_deref(), att_id.as_deref());
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(entry) = cache.get_mut(&msg_id) {
                    entry.invite_checked = true;
                    if let (Some((ics_uid, event_id, response)), Some(inv)) = (&found, entry.msg.invite.as_mut()) {
                        if inv.ics_uid.is_none() {
                            inv.ics_uid = ics_uid.clone();
                        }
                        if event_id.is_some() {
                            inv.event_id = event_id.clone();
                        }
                        if inv.response.is_none() && response.is_some() {
                            inv.response = *response;
                        }
                    }
                }
                if let Some((ics_uid, event_id, response)) = found {
                    tx.send(AppEvent::Mail(MailNews::InviteStatus { run, msg_id, ics_uid, event_id, response }));
                }
            }
        }

        let deadline = Instant::now() + REFRESH_EVERY;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(remaining) {
                Ok(WorkerCmd::Refresh) => break,
                Ok(WorkerCmd::RsvpUpdated { msg_id, status, event_id }) => {
                    apply_rsvp_to_cache(&mut cache, &msg_id, status, event_id.as_deref());
                }
                Ok(WorkerCmd::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
    }
}

impl Panel for MailPanel {
    fn id(&self) -> PanelId {
        PanelId::Mail
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        if due_on_open(self.loading, self.error.is_some(), self.fetched_at.map(|t| t.elapsed())) {
            self.request_refresh(ctx.tx);
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        // Fetching goes on, so the inbox is there the next time.
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        self.draw_head(p, RectF { h: HEAD_H, ..area }, hits);
        let list = RectF { y: area.y + HEAD_H + HEAD_GAP, h: area.h - HEAD_H - HEAD_GAP, ..area };
        if self.messages.is_empty() {
            self.draw_empty(p, list, hits);
            return;
        }
        let all = list_height(&self.messages);
        self.scroll = self.scroll.min((all - list.h).max(0.0)).max(0.0);
        p.push_clip(list);
        let mut y = list.y - self.scroll;
        for msg in &self.messages {
            let h = row_height(msg);
            let card = RectF { x: list.x, y, w: list.w, h };
            if card.y + card.h > list.y && card.y < list.y + list.h {
                self.draw_row(p, card, list, msg, hits);
            }
            y += h + ROW_GAP;
        }
        p.pop_clip();
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Mail(a) = a else { return false };
        self.gws_cfg = ctx.cfg.mail.gws.clone();
        match a {
            MailAction::Refresh => {
                self.request_refresh(ctx.tx);
                true
            }
            MailAction::Open(thread_id) => {
                system::open(&gmail_thread_url(thread_id));
                ctx.tx.send(AppEvent::CloseIsland);
                false
            }
            MailAction::Archive(id) => {
                self.run_row_action(id.clone(), RowAction::Archive, ctx.tx.clone());
                true
            }
            MailAction::Delete(id) => {
                self.run_row_action(id.clone(), RowAction::Delete, ctx.tx.clone());
                true
            }
            MailAction::Rsvp(id, status) => {
                self.run_rsvp(id.clone(), *status, ctx.tx.clone());
                true
            }
        }
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        if matches!(e, AppEvent::ConfigChanged) {
            if self.gws_cfg == ctx.cfg.mail.gws {
                return false;
            }
            self.gws_cfg = ctx.cfg.mail.gws.clone();
            self.start_worker(ctx.tx.clone(), self.gws_cfg.clone());
            return true;
        }
        let AppEvent::Mail(news) = e else { return false };
        match news {
            MailNews::Inbox { run, result } => {
                if *run != self.run {
                    return false;
                }
                self.loading = false;
                self.loaded_once = true;
                match result {
                    Ok(incoming) => {
                        let mut msgs = incoming.clone();
                        // Preserve any known RSVP answers across refreshes.
                        let old_rsvp: HashMap<&str, &InviteInfo> = self
                            .messages
                            .iter()
                            .filter_map(|m| Some((m.id.as_str(), m.invite.as_ref()?)))
                            .collect();
                        for m in &mut msgs {
                            if let (Some(new_inv), Some(old_inv)) = (m.invite.as_mut(), old_rsvp.get(m.id.as_str())) {
                                if new_inv.response.is_none() {
                                    new_inv.response = old_inv.response;
                                }
                                if new_inv.event_id.is_none() {
                                    new_inv.event_id = old_inv.event_id.clone();
                                }
                            }
                        }
                        // Hide rows currently mid-archive/delete.
                        msgs.retain(|m| !self.pending_restore.contains_key(&m.id));
                        self.messages = msgs;
                        self.error = None;
                        self.fetched_at = Some(Instant::now());
                    }
                    Err(err) => {
                        self.error = Some(*err);
                    }
                }
                true
            }
            MailNews::InviteStatus { run, msg_id, ics_uid, event_id, response } => {
                if *run != self.run {
                    return false;
                }
                let Some(inv) = self.messages.iter_mut().find(|m| m.id == *msg_id).and_then(|m| m.invite.as_mut()) else {
                    return false;
                };
                if inv.ics_uid.is_none() {
                    inv.ics_uid = ics_uid.clone();
                }
                if event_id.is_some() {
                    inv.event_id = event_id.clone();
                }
                if response.is_some() {
                    inv.response = *response;
                }
                true
            }
            MailNews::ActionDone { msg_id, result, .. } => {
                match result {
                    Ok(()) => {
                        self.pending_restore.remove(msg_id);
                    }
                    Err(err) => {
                        self.restore_failed(msg_id, *err);
                    }
                }
                true
            }
            MailNews::RsvpDone { msg_id, status, event_id, result } => {
                if let Some(inv) = self.messages.iter_mut().find(|m| m.id == *msg_id).and_then(|m| m.invite.as_mut()) {
                    inv.busy = false;
                    if result.is_ok() {
                        inv.response = Some(*status);
                        if event_id.is_some() {
                            inv.event_id = event_id.clone();
                        }
                    }
                }
                if result.is_ok()
                    && let Some(w) = &self.worker
                {
                    let _ = w.cmd.send(WorkerCmd::RsvpUpdated {
                        msg_id: msg_id.clone(),
                        status: *status,
                        event_id: event_id.clone(),
                    });
                }
                if let Err(err) = result {
                    self.error = Some(*err);
                }
                true
            }
        }
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        if self.messages.is_empty() {
            return false;
        }
        self.scroll = (self.scroll - delta as f32 / 120.0 * WHEEL_STEP).max(0.0);
        true
    }
}

impl Drop for MailPanel {
    fn drop(&mut self) {
        self.stop_worker();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::panel::now_unix_ms;

    fn sample_msg(id: &str, from: &str, subject: &str, unread: bool, invite: Option<InviteInfo>) -> MailMessage {
        MailMessage {
            id: id.into(),
            thread_id: format!("thr-{id}"),
            from: from.into(),
            subject: subject.into(),
            date_ms: now_unix_ms(),
            unread,
            invite,
        }
    }

    #[test]
    fn optimistic_remove_restores_row_and_sets_error_when_gws_fails() {
        let mut p = MailPanel::default();
        p.messages = vec![
            sample_msg("1", "Ada", "First", true, None),
            sample_msg("2", "Ben", "Second", false, None),
            sample_msg("3", "Cleo", "Third", false, None),
        ];
        assert!(p.take_for_action("2").is_some());
        assert_eq!(p.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["1", "3"]);

        p.restore_failed("2", MailError::Failed);
        assert_eq!(p.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["1", "2", "3"]);
        assert_eq!(p.error, Some(MailError::Failed));
    }

    #[test]
    fn opening_the_tab_fetches_only_when_the_list_is_stale_or_failed() {
        let fresh = Some(Duration::from_secs(60));
        let stale = Some(REFRESH_EVERY + Duration::from_secs(1));
        assert!(!due_on_open(false, false, fresh));
        assert!(due_on_open(false, false, stale));
        assert!(due_on_open(false, true, fresh));
        assert!(due_on_open(false, false, None));
        assert!(!due_on_open(true, true, stale), "a fetch is already on its way");
    }

    #[test]
    fn rsvp_update_updates_cached_response_and_skips_re_lookup() {
        let mut cache = HashMap::new();
        let msg = sample_msg(
            "m1",
            "Ada",
            "Sync",
            true,
            Some(InviteInfo {
                ics_uid: Some("u1".into()),
                ics_attachment_id: None,
                event_id: None,
                response: Some(RsvpStatus::NeedsAction),
                busy: false,
            }),
        );
        cache.insert("m1".into(), CachedMsg { msg, invite_checked: false });
        apply_rsvp_to_cache(&mut cache, "m1", RsvpStatus::Accepted, Some("ev42"));
        let entry = &cache["m1"];
        assert!(entry.invite_checked);
        let inv = entry.msg.invite.as_ref().unwrap();
        assert_eq!(inv.response, Some(RsvpStatus::Accepted));
        assert_eq!(inv.event_id.as_deref(), Some("ev42"));
    }

    #[test]
    fn invite_rows_are_taller_and_action_buttons_stay_inside_card() {
        let normal = sample_msg("1", "Ada", "Hello", false, None);
        let invite = sample_msg(
            "2",
            "Ben",
            "Sync",
            true,
            Some(InviteInfo {
                ics_uid: Some("u1".into()),
                ics_attachment_id: None,
                event_id: None,
                response: Some(RsvpStatus::Accepted),
                busy: false,
            }),
        );
        assert!(row_height(&invite) > row_height(&normal));
        let card = RectF { x: 16.0, y: 50.0, w: 464.0, h: row_height(&normal) };
        let btns = action_buttons(card);
        for b in btns {
            assert!(b.x >= card.x && b.x + b.w <= card.x + card.w);
            assert!(b.y >= card.y && b.y + b.h <= card.y + card.h);
        }
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_mail() {
        let now = now_unix_ms();
        let mut p = MailPanel::default();
        p.loaded_once = true;
        p.messages = vec![
            MailMessage {
                id: "m1".into(),
                thread_id: "t1".into(),
                from: "Maya Lin".into(),
                subject: "Invitation: Architecture & Q4 Planning Review".into(),
                date_ms: now - 15 * 60_000,
                unread: true,
                invite: Some(InviteInfo {
                    ics_uid: Some("demo-uid-1@example.com".into()),
                    ics_attachment_id: None,
                    event_id: Some("ev1".into()),
                    response: Some(RsvpStatus::Accepted),
                    busy: false,
                }),
            },
            MailMessage {
                id: "m2".into(),
                thread_id: "t2".into(),
                from: "Samira Patel".into(),
                subject: "Updated floor plans, lighting notes, and contractor schedule for next Tuesday".into(),
                date_ms: now - 2 * 3600_000,
                unread: true,
                invite: None,
            },
            MailMessage {
                id: "m3".into(),
                thread_id: "t3".into(),
                from: "Northwind Parcel".into(),
                subject: "Your package arrives tomorrow before 18:00".into(),
                date_ms: now - 28 * 3600_000,
                unread: false,
                invite: None,
            },
            MailMessage {
                id: "m4".into(),
                thread_id: "t4".into(),
                from: "Tomasz Kowalski".into(),
                subject: "Photos from the trail run".into(),
                date_ms: now - 4 * 24 * 3600_000,
                unread: false,
                invite: None,
            },
        ];
        crate::ui::painter::shot::tab(PanelId::Mail, |painter, area, hits| p.draw(painter, area, hits));
    }
}
