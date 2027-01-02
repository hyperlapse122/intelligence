use orbit_rules::{
    merge::{self, Conflict, Merge, MergeError, Merged},
    text::{MAX_DRAFT, fits},
};
use orbit_types::{DraftHead, ErrorCode, RequestId, Resolution, SaveDraft};
use serde::{Deserialize, Serialize};

/// A change of the shared draft that the server has not accepted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftEdit {
    /// The server's draft that the person started from. It stays until the server accepts.
    pub base: DraftHead,
    /// What the person wrote. A text over the limit is kept here and not sent.
    pub text: String,
    /// The newest draft of the server, which the change is saved on top of.
    pub onto: DraftHead,
    pub merge: MergeState,
    pub request_id: RequestId,
    /// The save that was sent and not answered. It is repeated unchanged, because the server may
    /// have accepted it.
    pub sent: Option<SaveDraft>,
    pub refused: Option<ErrorCode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeState {
    /// Nobody else changed the draft.
    NotNeeded,
    Merged(Merged),
    /// Waits for the person. Nothing is sent.
    Conflicted(Conflict),
    Resolved {
        resolution: Resolution,
        merged: Merged,
    },
}

impl DraftEdit {
    pub fn new(base: &DraftHead, text: String, request_id: RequestId) -> Self {
        Self {
            base: base.clone(),
            text,
            onto: base.clone(),
            merge: MergeState::NotNeeded,
            request_id,
            sent: None,
            refused: None,
        }
    }

    /// The text for the editor.
    pub fn content(&self) -> &str {
        match &self.merge {
            MergeState::Merged(merged) | MergeState::Resolved { merged, .. } => &merged.text,
            MergeState::NotNeeded | MergeState::Conflicted(_) => &self.text,
        }
    }

    /// The server already has this text, so there is nothing to send or to ask.
    pub fn is_settled(&self) -> bool {
        self.sent.is_none() && self.content() == self.onto.text
    }

    pub fn edit(&mut self, text: String, request_id: RequestId) {
        self.continue_from_merge();
        self.text = text;
        self.changed(request_id);
    }

    /// The server's draft is now `head`.
    pub fn rebase(&mut self, head: &DraftHead, request_id: RequestId) {
        if self.sent.is_some() || self.onto.revision == head.revision {
            return;
        }
        if matches!(self.merge, MergeState::Resolved { .. }) {
            self.continue_from_merge();
        }
        self.onto = head.clone();
        self.changed(request_id);
    }

    /// The server accepted a save, and the person has typed on since it was sent.
    pub fn continue_from(&mut self, head: DraftHead) {
        self.base = head.clone();
        self.onto = head;
        self.merge = MergeState::NotNeeded;
    }

    pub fn resolve(
        &mut self,
        resolution: Resolution,
        request_id: RequestId,
    ) -> Result<(), MergeError> {
        if let MergeState::Conflicted(conflict) = &self.merge {
            let merged = merge::resolve(Some(conflict), &self.text, &self.onto.text, &resolution)?;
            self.merge = MergeState::Resolved { resolution, merged };
            self.request_id = request_id;
            self.refused = None;
        }
        Ok(())
    }

    pub fn next_save(&self) -> Option<SaveDraft> {
        if self.sent.is_some() {
            return self.sent.clone();
        }
        let resolution = match &self.merge {
            MergeState::Conflicted(_) => return None,
            MergeState::Resolved { resolution, .. } => Some(resolution.clone()),
            MergeState::NotNeeded | MergeState::Merged(_) => None,
        };
        fits(&self.text, MAX_DRAFT).then(|| SaveDraft {
            request_id: self.request_id.clone(),
            expected: self.onto.revision.clone(),
            base: self.base.revision.clone(),
            text: self.text.clone(),
            resolution,
        })
    }

    /// The merged text was on screen, so later changes build on it and on the head it contains.
    fn continue_from_merge(&mut self) {
        if let MergeState::Merged(merged) | MergeState::Resolved { merged, .. } = &self.merge {
            self.text = merged.text.clone();
            self.base = self.onto.clone();
            self.merge = MergeState::NotNeeded;
        }
    }

    fn changed(&mut self, request_id: RequestId) {
        self.request_id = request_id;
        self.refused = None;
        self.merge = if self.base.revision == self.onto.revision || self.text == self.onto.text {
            MergeState::NotNeeded
        } else {
            match merge::merge(&self.base.text, &self.text, &self.onto.text) {
                Ok(Merge::Merged(merged)) => MergeState::Merged(merged),
                Ok(Merge::Conflicted(conflict)) => MergeState::Conflicted(conflict),
                // The text is over the limit. The merge waits until the person shortens it.
                Err(_) => MergeState::NotNeeded,
            }
        };
    }
}
