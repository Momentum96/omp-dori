//! A short display request can refer only to a counts question we actually posted. Keep
//! the link to the next message, not its text. A restart forgets the question.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use super::Inbound;

pub(crate) const DAY_MS: i64 = 24 * 60 * 60 * 1000;
pub(crate) const HEADER: &str =
    "Guidance proposal (replaces the previous one for this file):\n```\n";
pub(super) const CONTINUED: &str = "Guidance proposal (continued):\n```\n";

/// These posts require an exact receipt; matching a header grants no authority.
pub(super) fn exact(text: &str) -> bool {
    text.starts_with(HEADER) || text.starts_with(CONTINUED) || invitation(text)
}

/// Match a positive count and an explicit question about display here. Matching
/// the whole post excludes quoted examples, additional questions and other destinations.
pub(super) fn invitation(text: &str) -> bool {
    let counts = |body: &str, labels: [&str; 3], unit: &str| {
        let mut fields = body.split(", ");
        let mut any = false;
        for label in labels {
            let Some(n) = fields
                .next()
                .and_then(|s| s.strip_prefix(label))
                .and_then(|s| s.strip_suffix(unit))
                .and_then(|s| s.parse::<u32>().ok())
            else {
                return false;
            };
            any |= n > 0;
        }
        any && fields.next().is_none()
    };
    if let Some(body) = text
        .strip_prefix("Guidance edits: ")
        .and_then(|s| s.strip_suffix(". Show the edits here?"))
    {
        return counts(body, ["duplicates ", "expired ", "outdated "], "");
    }
    if let Some(body) = text
        .strip_prefix("지침 수정안: ")
        .and_then(|s| s.strip_suffix(". 여기서 수정안을 보여드릴까요?"))
    {
        return counts(body, ["중복 ", "만료 ", "오래된 항목 "], "건");
    }
    // Counts by kind are preferred, but a review can report just the total.
    text.strip_prefix("지침 수정안 ")
        .and_then(|s| s.strip_suffix("건입니다. 이 스레드에 수정안을 보여드릴까요?"))
        .or_else(|| {
            text.strip_prefix("I found ")?
                .strip_suffix(" guidance edits. Would you like me to show them here?")
        })
        .and_then(|n| n.parse::<u32>().ok())
        .is_some_and(|n| n > 0)
}

struct Question {
    room: String,
    remote: String,
    posted: i64,
    reply: Option<String>,
}

/// One bounded set per relay, shared with the hub. Only a real hand-off can later
/// prove that the linked message is the owner's original and actually asks to show.
#[derive(Default)]
pub(crate) struct Invitations {
    questions: Mutex<VecDeque<Question>>,
    // Telegram and Slack can retain citation prose with inline code removed. That
    // evidence alone must not authorize disclosure (the missing word could be “not”).
    direct: Mutex<VecDeque<(String, String)>>,
}

const RECENT: usize = 200;

impl Invitations {
    // None starts a send (even a lost receipt can change the conversation).
    // Only a confirmed question opens a new link; already answered questions
    // remain usable for the other files in the same review.
    pub(super) fn posted(&self, room: &str, question: Option<String>, now: i64) {
        let mut open = self
            .questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        open.retain(|q| {
            (0..DAY_MS).contains(&now.saturating_sub(q.posted))
                && (q.room != room || (question.is_none() && q.reply.is_some()))
        });
        if let Some(remote) = question {
            // Never grow beyond the relay's recent owner-message window.
            if open.len() == RECENT {
                open.pop_front();
            }
            open.push_back(Question {
                room: room.into(),
                remote,
                posted: now,
                reply: None,
            });
        }
    }

    pub(super) fn received(&self, msg: &Inbound) {
        if msg.authenticated_owner
            && !msg.edited
            && let Some(text) = msg.control_text()
            && !crate::store::relay::owner_preview(text).1
            && (text.contains("지침")
                || text.split_whitespace().any(|s| {
                    s.trim_matches(|c: char| !c.is_alphabetic())
                        .eq_ignore_ascii_case("guidance")
                }))
        {
            let mut recent = self.direct.lock().unwrap_or_else(PoisonError::into_inner);
            if recent.len() == RECENT {
                recent.pop_front();
            }
            recent.push_back((msg.room.clone(), msg.message.clone()));
        }
        let mut open = self
            .questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        open.retain_mut(|q| {
            if q.room != msg.room || q.reply.is_some() {
                return true;
            }
            // Only the first admitted message can answer an open question. Even
            // an ineligible participant or a reply to something else ends its context.
            let addressed = match &msg.reply_to {
                Some(id) => id == &q.remote,
                None => msg.plain && msg.data.is_empty(),
            };
            if !addressed
                || !msg.authenticated_owner
                || msg.edited
                || msg.control_text().is_none()
                || !msg.attachments.is_empty()
                || msg.sent_ms.is_none_or(|sent| sent <= q.posted)
            {
                return false;
            }
            q.reply = Some(msg.message.clone());
            true
        });
    }

    pub(crate) fn invited(&self, room: &str, message: &str, now: i64) -> bool {
        self.questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|q| {
                q.room == room
                    && q.reply.as_deref() == Some(message)
                    && (0..DAY_MS).contains(&now.saturating_sub(q.posted))
            })
    }

    pub(crate) fn direct(&self, room: &str, message: &str) -> bool {
        self.direct
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(r, m)| r == room && m == message)
    }

    pub(super) fn clear(&self) {
        self.questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.direct
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_assent_requires_a_live_counts_question_and_the_right_reply() {
        let question = "Guidance edits: duplicates 1, expired 0, outdated 2. Show the edits here?";
        assert!(invitation(question));
        for text in [
            question.replace("here", "elsewhere"),
            format!("> {question}"),
            question.replace(['1', '2'], "0"),
            format!("{question} Or apply them?"),
            "2 guidance edits".to_string(),
        ] {
            assert!(!invitation(&text));
        }
        let open = Invitations::default();
        let mut msg = Inbound {
            room: "room".into(),
            parent: None,
            message: "m".into(),
            seq: 1,
            sent_ms: Some(101),
            reply_to: Some("posted".into()),
            text: "yes, show me".into(),
            control_start: Some(0),
            citation_only: None,
            data: vec![],
            attachments: vec![],
            plain: false,
            authenticated_owner: true,
            edited: false,
            stable: String::new(),
        };
        let received = |inbound: &Inbound| {
            open.posted("room", Some("posted".into()), 100);
            open.received(inbound);
            open.invited("room", "m", 102)
        };
        assert!(received(&msg));
        assert!(!open.invited("room", "m", 100 + DAY_MS));
        open.clear();
        assert!(!open.invited("room", "m", 102));
        msg.sent_ms = Some(100);
        assert!(!received(&msg));
        msg.sent_ms = Some(101);
        msg.control_start = None;
        assert!(!received(&msg));
        msg.control_start = Some(0);
        msg.edited = true;
        assert!(!received(&msg));
        msg.edited = false;
        msg.authenticated_owner = false;
        assert!(!received(&msg));
        msg.authenticated_owner = true;
        open.received(&msg);
        assert!(!open.invited("room", "m", 102));
        open.posted("room", Some("posted".into()), 100);
        open.posted("another", None, 101);
        open.received(&msg);
        assert!(open.invited("room", "m", 102));
        open.posted("room", Some("posted".into()), 100);
        open.posted("room", None, 101);
        open.received(&msg);
        assert!(!open.invited("room", "m", 102));
    }
}
