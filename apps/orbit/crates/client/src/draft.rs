//! The shared draft on this device, as at most two texts. [`Outgoing`] is a save that the person
//! finished. It never changes, and only an answer of the server or a newer draft ends it.
//! [`DraftEdit`] is what the person wrote after that.
//!
//! Every change goes through [`Unsent::replace_draft`]. It compares the texts and merges before and
//! after, and puts what would be gone into the list of past merges. So a transition cannot forget
//! to keep something. A text leaves without being listed only when the server accepted it, the
//! person typed over it in an editor that showed it, or the person discarded it. Equal texts say
//! nothing about that: an answer or a change that was taken back can look the same as typing.

use crate::state::{MergeId, PastMerge, Unsent};
use orbit_rules::{
    merge::{self, Conflict, Merge, MergeError, Merged, Notice},
    text::{MAX_DRAFT, fits},
};
use orbit_types::{DraftHead, ErrorCode, RequestId, Resolution, Revision, SaveDraft};
use serde::{Deserialize, Serialize};

/// What the person wrote, and the two texts that it is compared with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    /// What was on screen when the person started.
    pub base: DraftHead,
    pub basis: Basis,
    /// What the person wrote. A text over the limit is kept here and not sent.
    pub text: String,
    /// What the change goes on top of: the result of the save before it, or else the newest draft
    /// of the server.
    pub onto: DraftHead,
    /// Together with the revision of `onto` it names the question about this change.
    pub request_id: RequestId,
}

/// What a comparison with the base can say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// The base is a draft of the server, which can repeat the comparison.
    Server,
    /// Only this device knows the base, so the server gets the finished text.
    Screen,
    /// A comparison could silently bring back what another person removed, or a third text was
    /// open. The person chooses between the two complete versions, whatever happens to the save
    /// before them.
    Unclear,
}

/// The text that the person is working on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftEdit {
    #[serde(flatten)]
    pub change: Change,
    /// The person typed this over the result of the outgoing save, or an answer listed that result.
    /// So the result does not have to be listed when the save ends.
    pub replaces_outgoing: bool,
    pub merge: MergeState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeState {
    /// The text already contains `onto`.
    NotNeeded,
    /// The text is over the limit. The merge waits until the person shortens it.
    TooLong,
    Merged(Merged),
    /// Waits for the person. Nothing is sent.
    Conflicted(Conflict),
}

/// A save that waits for the server: a text that was sent, or a decision from the moment it is
/// made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outgoing {
    #[serde(flatten)]
    pub change: Change,
    /// The decision of the person, in words that the server can repeat.
    pub resolution: Option<Resolution>,
    /// The draft after this save, as the editor shows it.
    pub result: Merged,
    /// How often it was sent without a definite answer. The server may have accepted each of them.
    pub unanswered: u32,
    /// Why the server refused it last time. An invalid save is not sent again.
    pub refused: Option<ErrorCode>,
}

impl Change {
    /// The person went back to a draft that the server has.
    fn is_on_server(&self) -> bool {
        self.basis == Basis::Server && self.text == self.base.text
    }
}

impl DraftEdit {
    fn new(change: Change) -> Self {
        let Change {
            base, text, onto, ..
        } = &change;
        let is_clear = change.basis != Basis::Unclear;
        let merge = if *text == onto.text {
            MergeState::NotNeeded
        } else if !fits(text, MAX_DRAFT) {
            MergeState::TooLong
        } else if is_clear && base.text == onto.text {
            MergeState::NotNeeded
        } else {
            match merge::merge(&base.text, text, &onto.text) {
                Ok(Merge::Merged(merged)) if is_clear => MergeState::Merged(merged),
                Ok(Merge::Conflicted(conflict)) if is_clear => MergeState::Conflicted(conflict),
                _ => MergeState::Conflicted(Conflict::whole(&base.text, text, &onto.text)),
            }
        };
        Self {
            change,
            replaces_outgoing: false,
            merge,
        }
    }

    /// The text for the editor.
    pub fn content(&self) -> &str {
        match &self.merge {
            MergeState::Merged(merged) => &merged.text,
            MergeState::NotNeeded | MergeState::TooLong | MergeState::Conflicted(_) => {
                &self.change.text
            }
        }
    }

    fn notices(&self) -> &[Notice] {
        match &self.merge {
            MergeState::Merged(merged) => &merged.notices,
            MergeState::NotNeeded | MergeState::TooLong | MergeState::Conflicted(_) => &[],
        }
    }

    /// Whether the editor shows a text that contains `onto`.
    fn is_on_top(&self) -> bool {
        let Change {
            base, basis, onto, ..
        } = &self.change;
        matches!(self.merge, MergeState::Merged(_))
            || (*basis != Basis::Unclear && base.text == onto.text)
    }
}

impl Outgoing {
    /// It only depends on what never changes, so a repeated save is the same.
    fn save(&self) -> SaveDraft {
        let Change {
            base,
            basis,
            text,
            onto,
            request_id,
        } = &self.change;
        let finished = || Resolution::Text(self.result.text.clone());
        SaveDraft {
            request_id: request_id.clone(),
            expected: onto.revision.clone(),
            base: base.revision.clone(),
            text: text.clone(),
            resolution: self
                .resolution
                .clone()
                .or_else(|| (*basis == Basis::Screen).then(finished)),
        }
    }

    /// The draft that a later change is based on.
    fn head(&self) -> DraftHead {
        DraftHead {
            revision: self.change.onto.revision.clone(),
            text: self.result.text.clone(),
        }
    }
}

impl Unsent {
    /// What the editor shows.
    pub(crate) fn shown(&self, head: &DraftHead) -> DraftHead {
        match &self.draft {
            Some(draft) => DraftHead {
                revision: draft.change.onto.revision.clone(),
                text: draft.content().to_owned(),
            },
            None => self.target(head),
        }
    }

    fn target(&self, head: &DraftHead) -> DraftHead {
        self.outgoing
            .as_ref()
            .map_or_else(|| head.clone(), Outgoing::head)
    }

    /// Replaces both texts in the event with the id `event`. `known` is a text that may go without
    /// being listed: the server accepted it, or this event typed over it or listed it.
    fn replace_draft(
        &mut self,
        outgoing: Option<Outgoing>,
        draft: Option<DraftEdit>,
        known: Option<&str>,
        event: &RequestId,
    ) {
        let outgoing = std::mem::replace(&mut self.outgoing, outgoing);
        let draft = std::mem::replace(&mut self.draft, draft);
        self.list_what_is_gone(outgoing, draft, known, event);
        // Nothing is left to send when the text below already says the same.
        let is_settled = |draft: &mut DraftEdit| draft.content() == draft.change.onto.text;
        if let Some(draft) = self.draft.take_if(is_settled) {
            let known = draft.change.onto.text.clone();
            self.list_what_is_gone(None, Some(draft), Some(&known), event);
        }
    }

    fn list_what_is_gone(
        &mut self,
        outgoing: Option<Outgoing>,
        draft: Option<DraftEdit>,
        known: Option<&str>,
        event: &RequestId,
    ) {
        let replaces = draft.as_ref().is_some_and(|draft| draft.replaces_outgoing);
        let replaced = outgoing.as_ref().filter(|_| replaces);
        let replaced = replaced.map(|save| save.result.text.clone());
        let is_gone = |text: &str| {
            known != Some(text) && replaced.as_deref() != Some(text) && !self.holds(text)
        };
        let sent = self.outgoing.as_ref().map(|save| &save.change.request_id);
        let past = |change: &Change, mine: &str, notices: &[Notice]| {
            (mine.to_owned(), change.onto.text.clone(), notices.to_vec())
        };
        let mut gone = Vec::new();
        if let Some(Outgoing {
            change,
            resolution,
            result,
            ..
        }) = outgoing.filter(|save| sent != Some(&save.change.request_id))
        {
            let is_decision = resolution.is_some();
            let is_merge = !result.notices.is_empty() && !self.shows_merge_with(&change.onto);
            if is_decision || is_merge || is_gone(&change.text) {
                gone.push(past(&change, &change.text, &result.notices));
            }
            if is_decision && is_gone(&result.text) {
                gone.push(past(&change, &result.text, &[]));
            }
        }
        if let Some(draft) = draft.as_ref()
            && sent != Some(&draft.change.request_id)
        {
            let notices = draft.notices();
            let is_merge = !notices.is_empty() && !self.shows_merge_with(&draft.change.onto);
            if is_merge || (!draft.change.is_on_server() && is_gone(&draft.change.text)) {
                gone.push(past(&draft.change, &draft.change.text, notices));
            }
        }
        for (mine, theirs, notices) in gone {
            self.list(mine, theirs, notices, event);
        }
    }

    fn list(&mut self, mine: String, theirs: String, notices: Vec<Notice>, event: &RequestId) {
        let earlier = self.merges.iter().filter(|past| past.id.event == *event);
        let id = MergeId {
            event: event.clone(),
            number: earlier.count(),
        };
        self.merges.push(PastMerge {
            id,
            mine,
            theirs,
            notices,
        });
    }

    fn holds(&self, text: &str) -> bool {
        let in_outgoing = |save: &Outgoing| save.change.text == text || save.result.text == text;
        let in_draft = |draft: &DraftEdit| {
            [&draft.change.text, &draft.change.onto.text]
                .into_iter()
                .any(|own| own == text)
        };
        self.outgoing.as_ref().is_some_and(in_outgoing) || self.draft.as_ref().is_some_and(in_draft)
    }

    /// The same text is still merged, and the merge will be listed when it ends.
    fn shows_merge_with(&self, onto: &DraftHead) -> bool {
        let draft = self.draft.as_ref();
        draft.is_some_and(|draft| draft.change.onto == *onto && !draft.notices().is_empty())
    }

    /// The base for the next text of an editor that showed the content of `draft`.
    fn next_base(&self, draft: &DraftEdit) -> (DraftHead, Basis) {
        if !matches!(draft.merge, MergeState::Merged(_)) {
            return (draft.change.base.clone(), draft.change.basis);
        }
        let basis = if self.outgoing.is_some() {
            Basis::Screen
        } else {
            Basis::Server
        };
        (draft.change.onto.clone(), basis)
    }

    /// The person changed `shown` to `text`. What was on screen can be older than the newest texts,
    /// and then the newer changes must not look as if the person removed them.
    pub(crate) fn edit_draft(
        &mut self,
        head: &DraftHead,
        shown: DraftHead,
        text: String,
        id: RequestId,
    ) {
        if shown.text == text {
            return;
        }
        let known = shown.text.clone();
        let onto = self.target(head);
        let save = self.outgoing.as_ref();
        let replaces_outgoing = save.is_some_and(|save| save.result.text == known)
            || (self.draft.as_ref()).is_some_and(|draft| draft.replaces_outgoing);
        let edit = |base, basis, text| DraftEdit {
            replaces_outgoing,
            ..DraftEdit::new(Change {
                base,
                basis,
                text,
                onto: onto.clone(),
                request_id: id.clone(),
            })
        };
        let next = match &self.draft {
            None if self.outgoing.is_none() && shown.text == head.text => {
                edit(head.clone(), Basis::Server, text)
            }
            None => edit(shown, Basis::Screen, text),
            Some(draft) if draft.content() == text => return,
            Some(draft) if draft.content() == shown.text => {
                let (base, basis) = self.next_base(draft);
                edit(base, basis, text)
            }
            // The merge was not on screen yet, so it is made again with the new text.
            Some(draft) if draft.change.text == shown.text => {
                edit(draft.change.base.clone(), draft.change.basis, text)
            }
            // Another editor changed something else meanwhile.
            Some(draft) => {
                let joined = DraftEdit::new(Change {
                    base: shown.clone(),
                    basis: Basis::Screen,
                    text: text.clone(),
                    onto: DraftHead {
                        revision: onto.revision.clone(),
                        text: draft.content().to_owned(),
                    },
                    request_id: id.clone(),
                });
                if let MergeState::Merged(Merged { text, .. }) = &joined.merge {
                    let (base, basis) = self.next_base(draft);
                    let next = edit(base, basis, text.clone());
                    self.replace_draft(self.outgoing.clone(), Some(joined), Some(&known), &id);
                    next
                } else {
                    // Three texts are open. The earlier one goes to the list.
                    edit(shown, Basis::Unclear, text)
                }
            }
        };
        self.replace_draft(self.outgoing.clone(), Some(next), Some(&known), &id);
        let is_invalid = |save: &Outgoing| save.refused == Some(ErrorCode::Invalid);
        if self.draft.is_some() && self.outgoing.as_ref().is_some_and(is_invalid) {
            self.reopen_draft(head, id);
        }
    }

    /// The newest draft of the server is now `head`.
    pub(crate) fn rebase_draft(&mut self, head: &DraftHead, id: RequestId) {
        if let Some(save) = &self.outgoing {
            // A save that the server certainly does not have would be a conflict now. An invalid one
            // waits for the person, whatever the others write.
            let can_wait = save.unanswered > 0 || save.refused == Some(ErrorCode::Invalid);
            if !can_wait && save.change.onto.revision != head.revision {
                self.reopen_draft(head, id);
            }
        } else if let Some(draft) = &self.draft
            && draft.change.onto.revision != head.revision
        {
            let next = DraftEdit::new(Change {
                onto: head.clone(),
                request_id: id.clone(),
                ..draft.change.clone()
            });
            self.replace_draft(None, Some(next), None, &id);
        }
    }

    /// The outgoing save ended and the server does not have it, as far as anybody knows. What it
    /// contains goes back into the text that the person works on.
    fn reopen_draft(&mut self, head: &DraftHead, id: RequestId) {
        let Some(save) = &self.outgoing else {
            return;
        };
        // An earlier attempt may have been accepted, and then somebody changed that draft.
        let is_unclear = save.unanswered > 0;
        let on_result = |text: &str| Change {
            base: save.change.onto.clone(),
            basis: if is_unclear {
                Basis::Unclear
            } else {
                Basis::Server
            },
            text: text.to_owned(),
            onto: head.clone(),
            request_id: id.clone(),
        };
        let next = match &self.draft {
            None if save.resolution.is_none() && !is_unclear => Change {
                onto: head.clone(),
                request_id: if head.revision == save.change.onto.revision {
                    save.change.request_id.clone()
                } else {
                    id.clone()
                },
                ..save.change.clone()
            },
            None => on_result(&save.result.text),
            Some(draft) if draft.is_on_top() => on_result(draft.content()),
            // Three texts are open. The saved one goes to the list.
            Some(draft) => Change {
                basis: Basis::Unclear,
                onto: head.clone(),
                request_id: id.clone(),
                ..draft.change.clone()
            },
        };
        self.replace_draft(None, Some(DraftEdit::new(next)), None, &id);
    }

    /// Answers the question with the id `question` about `head`. Returns `false` when that question
    /// is not open any more.
    pub(crate) fn resolve_draft(
        &mut self,
        question: &RequestId,
        head: &Revision,
        resolution: Resolution,
        id: RequestId,
    ) -> Result<bool, MergeError> {
        let Some(draft) = &self.draft else {
            return Ok(false);
        };
        let MergeState::Conflicted(conflict) = &draft.merge else {
            return Ok(false);
        };
        let Change {
            basis, text, onto, ..
        } = &draft.change;
        if draft.change.request_id != *question || onto.revision != *head {
            return Ok(false);
        }
        let result = merge::resolve(Some(conflict), text, &onto.text, &resolution)?;
        if self.outgoing.is_some() {
            // The other text is this device's own and is on its way, so the answer is a change of it.
            // The server gets the answer alone, and the list keeps both versions.
            let (mine, theirs) = (text.clone(), onto.text.clone());
            let next = DraftEdit {
                replaces_outgoing: true,
                ..DraftEdit::new(Change {
                    base: onto.clone(),
                    basis: Basis::Screen,
                    text: result.text,
                    onto: onto.clone(),
                    request_id: id.clone(),
                })
            };
            self.list(mine.clone(), theirs, result.notices, &id);
            self.replace_draft(self.outgoing.clone(), Some(next), Some(&mine), &id);
            return Ok(true);
        }
        let resolution = match resolution {
            // The server does not know the choices of this client's own question.
            Resolution::Picks(_) if *basis != Basis::Server => {
                if result.text == *text {
                    Resolution::Mine
                } else if result.text == onto.text {
                    Resolution::Theirs
                } else {
                    Resolution::Text(result.text.clone())
                }
            }
            resolution => resolution,
        };
        let save = Outgoing {
            change: Change {
                request_id: id.clone(),
                ..draft.change.clone()
            },
            resolution: Some(resolution),
            result,
            unanswered: 0,
            refused: None,
        };
        self.replace_draft(Some(save), None, None, &id);
        Ok(true)
    }

    /// The save to send now, and whether it has to be stored first.
    pub(crate) fn send_draft(&mut self) -> Option<(SaveDraft, bool)> {
        if self.outgoing.is_none() {
            let draft = self.draft.as_ref()?;
            let result = match &draft.merge {
                MergeState::NotNeeded => Merged {
                    text: draft.change.text.clone(),
                    notices: Vec::new(),
                },
                MergeState::Merged(merged) => merged.clone(),
                MergeState::TooLong | MergeState::Conflicted(_) => return None,
            };
            let save = Outgoing {
                change: draft.change.clone(),
                resolution: None,
                result,
                unanswered: 0,
                refused: None,
            };
            let id = save.change.request_id.clone();
            self.replace_draft(Some(save), None, None, &id);
        }
        let save = self.outgoing.as_mut()?;
        if save.refused == Some(ErrorCode::Invalid) {
            return None;
        }
        let is_first = save.unanswered == 0;
        save.unanswered += 1;
        Some((save.save(), is_first))
    }

    /// The save that an answer of the server is about. A decision that was made after the person
    /// discarded that save was not sent yet.
    pub(crate) fn sent_draft(&self) -> Option<&Outgoing> {
        self.outgoing.as_ref().filter(|save| save.unanswered > 0)
    }

    /// The server accepted the save that was sent and made `head`. The newest draft is `newest`.
    pub(crate) fn draft_saved(&mut self, head: DraftHead, newest: &DraftHead, id: &RequestId) {
        if self.sent_draft().is_none() {
            return;
        }
        let next = self.draft.as_ref().map(|draft| {
            let (base, basis) = self.next_base(draft);
            DraftEdit::new(Change {
                basis: if basis == Basis::Unclear {
                    Basis::Unclear
                } else if base.text == head.text {
                    Basis::Server
                } else {
                    Basis::Screen
                },
                base: DraftHead {
                    revision: head.revision.clone(),
                    text: base.text,
                },
                text: draft.content().to_owned(),
                onto: newest.clone(),
                request_id: draft.change.request_id.clone(),
            })
        });
        self.replace_draft(None, next, Some(&head.text), id);
    }

    /// The server definitely refused the save that was sent. `newest` is the newest known draft.
    pub(crate) fn draft_refused(
        &mut self,
        code: ErrorCode,
        newest: Option<&DraftHead>,
        id: RequestId,
    ) {
        let Some(save) = self.outgoing.as_mut().filter(|save| save.unanswered > 0) else {
            return;
        };
        save.unanswered -= 1;
        save.refused = Some(code);
        // The person already has a later text, which an invalid one must not hold back.
        let is_over =
            code == ErrorCode::Conflict || (code == ErrorCode::Invalid && self.draft.is_some());
        if is_over {
            let newest = newest.unwrap_or(&save.change.onto).clone();
            self.reopen_draft(&newest, id);
        }
    }

    /// The person gives up everything that the server does not have.
    pub(crate) fn discard_draft(&mut self) {
        self.outgoing = None;
        self.draft = None;
    }

    /// The person has seen the merges up to `last`.
    pub(crate) fn forget_merges(&mut self, last: &MergeId) {
        if let Some(at) = self.merges.iter().position(|merge| merge.id == *last) {
            self.merges.drain(..=at);
        }
    }
}
