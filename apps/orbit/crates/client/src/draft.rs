use crate::state::{PastMerge, Unsent};
use orbit_rules::{
    merge::{self, Conflict, Merge, MergeError, Merged},
    text::{MAX_DRAFT, fits},
};
use orbit_types::{DraftHead, ErrorCode, RequestId, Resolution, Revision, SaveDraft};
use serde::{Deserialize, Serialize};

/// A change of the shared draft that the server has not accepted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftEdit {
    /// What the person started from. It stays until the server accepts.
    pub base: DraftHead,
    /// `base` is what the editor showed and not a draft of the server. The server cannot repeat
    /// such a merge, so it gets the finished text.
    pub is_local_base: bool,
    /// What the person wrote. A text over the limit is kept here and not sent.
    pub text: String,
    /// The newest draft of the server, which the change is saved on top of.
    pub onto: DraftHead,
    pub merge: MergeState,
    /// A comparison by lines could silently bring back what another person removed. The person
    /// chooses between the two complete versions.
    pub must_ask: bool,
    pub request_id: RequestId,
    /// The save that was sent and not answered. It is repeated unchanged, because the server may
    /// have accepted it.
    pub sent: Option<SentDraft>,
    pub refused: Option<ErrorCode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SentDraft {
    #[serde(flatten)]
    pub save: SaveDraft,
    /// The draft after this save, as the editor showed it.
    pub result: String,
    /// An earlier attempt had no answer.
    pub is_repeated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeState {
    /// The text already contains the newest draft of the server.
    NotNeeded,
    /// The text is over the limit. The merge waits until the person shortens it.
    TooLong,
    Merged(Merged),
    /// Waits for the person. Nothing is sent.
    Conflicted(Conflict),
    Resolved {
        /// What the server needs to get the same result.
        resolution: Resolution,
        merged: Merged,
    },
}

impl DraftEdit {
    /// The text for the editor.
    pub fn content(&self) -> &str {
        match &self.merge {
            MergeState::Merged(merged) | MergeState::Resolved { merged, .. } => &merged.text,
            MergeState::NotNeeded | MergeState::TooLong | MergeState::Conflicted(_) => &self.text,
        }
    }

    /// The server already has this text. A decision is still sent, so that the server can keep
    /// both versions.
    fn is_settled(&self) -> bool {
        self.sent.is_none()
            && !matches!(self.merge, MergeState::Resolved { .. })
            && self.content() == self.onto.text
    }

    /// Later changes build on the merged text and on the head that it contains. Returns the merge
    /// that this ends, which the person may not have seen.
    #[must_use]
    fn build_on_merge(&mut self) -> Option<PastMerge> {
        let (merged, is_decision) = match &self.merge {
            MergeState::Merged(merged) => (merged.clone(), false),
            MergeState::Resolved { merged, .. } => (merged.clone(), true),
            MergeState::NotNeeded | MergeState::TooLong | MergeState::Conflicted(_) => return None,
        };
        self.restart(self.onto.clone());
        self.merge = MergeState::NotNeeded;
        let mine = std::mem::replace(&mut self.text, merged.text);
        (is_decision || !merged.notices.is_empty()).then(|| PastMerge {
            id: self.request_id.clone(),
            mine,
            theirs: self.onto.text.clone(),
            notices: merged.notices,
        })
    }

    fn restart(&mut self, base: DraftHead) {
        self.base = base;
        self.is_local_base = false;
        self.must_ask = false;
    }

    /// Compares the text with the newest head, after one of them changed.
    fn compare(&mut self) {
        self.merge = if self.text == self.onto.text {
            self.restart(self.onto.clone());
            MergeState::NotNeeded
        } else if !fits(&self.text, MAX_DRAFT) {
            MergeState::TooLong
        } else if !self.is_local_base && self.base.revision == self.onto.revision {
            MergeState::NotNeeded
        } else {
            let (base, mine, theirs) = (&self.base.text, &self.text, &self.onto.text);
            match merge::merge(base, mine, theirs) {
                Ok(Merge::Merged(merged)) if !self.must_ask => MergeState::Merged(merged),
                Ok(Merge::Conflicted(conflict)) if !self.must_ask => {
                    MergeState::Conflicted(conflict)
                }
                _ => MergeState::Conflicted(Conflict::whole(base, mine, theirs)),
            }
        };
    }

    fn save(&self) -> Option<SaveDraft> {
        // The server refuses the same text again.
        if self.refused == Some(ErrorCode::Invalid) {
            return None;
        }
        let resolution = match &self.merge {
            MergeState::TooLong | MergeState::Conflicted(_) => return None,
            MergeState::Resolved { resolution, .. } => Some(resolution.clone()),
            MergeState::Merged(merged) if self.is_local_base => {
                Some(Resolution::Text(merged.text.clone()))
            }
            MergeState::NotNeeded | MergeState::Merged(_) => None,
        };
        Some(SaveDraft {
            request_id: self.request_id.clone(),
            expected: self.onto.revision.clone(),
            base: self.base.revision.clone(),
            text: self.text.clone(),
            resolution,
        })
    }
}

/// The draft and the list of past merges change together, so that no merge ends unlisted.
impl Unsent {
    /// The person changed `shown` to `text`. What was on screen can be older than `head` and than
    /// the merged text, and then the newer changes must not look as if the person removed them.
    pub(crate) fn edit_draft(
        &mut self,
        head: &DraftHead,
        shown: DraftHead,
        text: String,
        id: RequestId,
    ) {
        match &mut self.draft {
            None => {
                let is_local_base = shown.text != head.text;
                self.draft = Some(DraftEdit {
                    base: if is_local_base { shown } else { head.clone() },
                    is_local_base,
                    text,
                    onto: head.clone(),
                    merge: MergeState::NotNeeded,
                    must_ask: false,
                    request_id: id,
                    sent: None,
                    refused: None,
                });
            }
            Some(draft) if draft.content() == text => return,
            Some(draft) => {
                if draft.content() == shown.text {
                    self.merges.extend(draft.build_on_merge());
                    draft.text = text;
                } else if draft.text == shown.text {
                    // The merge was not on screen yet, so it is made again with the new text.
                    // Without a change of the person the new one lists nothing, so the earlier one,
                    // which may be on its way to the server, stays listed.
                    if text == draft.base.text {
                        self.merges.extend(draft.clone().build_on_merge());
                    }
                    draft.text = text;
                } else {
                    self.merges.extend(draft.build_on_merge());
                    let earlier = draft.text.clone();
                    if let Ok(Merge::Merged(merged)) = merge::merge(&shown.text, &text, &earlier) {
                        self.merges.push(PastMerge {
                            id: id.clone(),
                            mine: text,
                            theirs: earlier,
                            notices: merged.notices,
                        });
                        draft.text = merged.text;
                    } else {
                        // Three texts are open. The earlier one goes to the list, and the person
                        // chooses between the new one and the server's.
                        self.merges.push(PastMerge {
                            id: id.clone(),
                            mine: earlier,
                            theirs: draft.onto.text.clone(),
                            notices: Vec::new(),
                        });
                        draft.base = shown;
                        draft.is_local_base = true;
                        draft.must_ask = true;
                        draft.text = text;
                    }
                }
                draft.request_id = id;
                draft.refused = None;
            }
        }
        self.compare_draft();
    }

    /// The server's draft is now `head`.
    pub(crate) fn rebase_draft(&mut self, head: &DraftHead, id: &RequestId) {
        let Some(draft) = &mut self.draft else {
            return;
        };
        if draft.sent.is_some() || draft.onto.revision == head.revision {
            return;
        }
        if matches!(draft.merge, MergeState::Resolved { .. }) {
            self.merges.extend(draft.build_on_merge());
        }
        draft.onto = head.clone();
        draft.request_id = id.clone();
        draft.refused = None;
        self.compare_draft();
    }

    /// Returns `false` when there is no open question about this head.
    pub(crate) fn resolve_draft(
        &mut self,
        head: &Revision,
        resolution: Resolution,
        id: RequestId,
    ) -> Result<bool, MergeError> {
        let Some(draft) = &mut self.draft else {
            return Ok(false);
        };
        let MergeState::Conflicted(conflict) = &draft.merge else {
            return Ok(false);
        };
        if draft.onto.revision != *head {
            return Ok(false);
        }
        let (mine, theirs) = (&draft.text, &draft.onto.text);
        let merged = merge::resolve(Some(conflict), mine, theirs, &resolution)?;
        let resolution = match resolution {
            // The server does not know the choices of this client's own question.
            Resolution::Picks(_) if draft.is_local_base || draft.must_ask => {
                if merged.text == *mine {
                    Resolution::Mine
                } else if merged.text == *theirs {
                    Resolution::Theirs
                } else {
                    Resolution::Text(merged.text.clone())
                }
            }
            resolution => resolution,
        };
        draft.merge = MergeState::Resolved { resolution, merged };
        draft.request_id = id;
        draft.refused = None;
        Ok(true)
    }

    /// The save to send now, and whether it is a new one that has to be stored first.
    pub(crate) fn send_draft(&mut self) -> Option<(SaveDraft, bool)> {
        let draft = self.draft.as_mut()?;
        if let Some(sent) = &mut draft.sent {
            sent.is_repeated = true;
            return Some((sent.save.clone(), false));
        }
        let save = draft.save()?;
        draft.sent = Some(SentDraft {
            save: save.clone(),
            result: draft.content().to_owned(),
            is_repeated: false,
        });
        Some((save, true))
    }

    /// The server accepted the save that was sent and made `head`. The newest draft is `newest`.
    pub(crate) fn draft_saved(&mut self, head: DraftHead, newest: &DraftHead, id: &RequestId) {
        let Some(draft) = &mut self.draft else {
            return;
        };
        let Some(sent) = draft.sent.take() else {
            return;
        };
        self.merges.extend(draft.build_on_merge());
        if draft.request_id == sent.save.request_id {
            self.draft = None;
            return;
        }
        // The person typed on, either from the saved text or from what they had written for it.
        if !(draft.is_local_base && draft.must_ask) {
            let is_on_result = !draft.is_local_base && draft.base.revision == sent.save.expected;
            let text = if is_on_result {
                sent.result
            } else {
                sent.save.text
            };
            let is_local_base = text != head.text;
            let revision = head.revision.clone();
            draft.restart(DraftHead { revision, text });
            draft.is_local_base = is_local_base;
        }
        draft.onto = head;
        self.compare_draft();
        self.rebase_draft(newest, id);
    }

    /// The server definitely refused the save that was sent. `newest` is the newest known draft.
    pub(crate) fn draft_refused(&mut self, code: ErrorCode, newest: &DraftHead, id: &RequestId) {
        let Some(draft) = &mut self.draft else {
            return;
        };
        let Some(sent) = draft.sent.take() else {
            return;
        };
        if sent.is_repeated {
            // An earlier attempt may have been accepted, and then somebody changed that draft.
            self.merges.extend(draft.build_on_merge());
            draft.must_ask = true;
        }
        if code == ErrorCode::Conflict {
            self.rebase_draft(newest, id);
        } else {
            draft.refused = Some(code);
        }
    }

    fn compare_draft(&mut self) {
        if let Some(draft) = &mut self.draft {
            draft.compare();
            if draft.is_settled() {
                self.merges.extend(draft.build_on_merge());
                self.draft = None;
            }
        }
    }

    /// The person has seen the merges up to `last`.
    pub(crate) fn forget_merges(&mut self, last: &RequestId) {
        if let Some(at) = self.merges.iter().position(|merge| merge.id == *last) {
            self.merges.drain(..=at);
        }
    }
}
