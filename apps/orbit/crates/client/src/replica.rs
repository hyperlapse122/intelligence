use crate::{
    draft::{DraftEdit, MergeState},
    message::*,
    outbox::{self, NewGoal},
    reply::{Failure, Reply},
    state::*,
    sync::{Call, Page, Progress, Round, stage},
};
use orbit_rules::feature::allows_offline_search;
use orbit_types::{
    Action, Collection, Command, DeltaPage, DraftHead, ErrorCode, Feature, IndexPage, PersonId,
    RequestId, Resolution, Revision, Space, Submitted, TeamId,
};
use std::collections::{BTreeMap, BTreeSet};

/// What one event works with, apart from the replica.
pub(crate) struct Context<'a> {
    pub space: &'a Space,
    pub person: &'a PersonId,
    pub env: &'a Env,
    pub effects: &'a mut Vec<Effect>,
}

impl Context<'_> {
    pub(crate) fn refuse(&mut self, reason: RefusedEvent) {
        self.effects.push(Effect::Refused {
            space: self.space.clone(),
            reason,
        });
    }

    fn erase(&mut self, target: fn(Space) -> EraseTarget, lost_edits: usize) {
        self.effects.push(Effect::Erase {
            target: target(self.space.clone()),
            lost_edits,
        });
    }

    fn store(&mut self, part: StoredPart) {
        self.effects.push(Effect::Store {
            space: self.space.clone(),
            part,
        });
    }

    fn hide_answers(&mut self) {
        self.effects.push(Effect::HideAnswers {
            space: self.space.clone(),
        });
    }
}

/// What an answer means outside its own space.
pub(crate) enum Outcome {
    Continue,
    /// The person's current teams.
    Members(BTreeSet<TeamId>),
    /// The server no longer lets the person or device into this space.
    Revoked,
}

impl Replica {
    // ---- Leases ----

    /// Closes what may no longer be read. Returns whether the rows ended, so that answers to
    /// earlier requests are dropped.
    pub(crate) fn expire(&mut self, context: &mut Context) -> bool {
        let now = context.env.now;
        let is_over = |rows: &Rows| rows.period() > 0 && now >= rows.deadline();
        if self.rows.as_ref().is_some_and(is_over) {
            self.close(context);
            context.erase(EraseTarget::Rows, 0);
            if self.round.take().is_some() {
                self.end_round(true, context);
            }
            return true;
        }
        if self.index_deadline().is_some_and(|end| now >= end) {
            self.clear_index(context);
        }
        // A start without readable rows has nothing that could confirm the unsent edits.
        if self.rows.is_none() && !self.online {
            self.seal(context);
        }
        false
    }

    /// Without an offline period, data is only shown while the server answers.
    pub(crate) fn go_offline(&mut self, context: &mut Context) {
        self.online = false;
        if self.rows.as_ref().is_some_and(|rows| rows.period() == 0) {
            self.close(context);
        }
    }

    /// Forgets the downloaded data and hides the unsent edits.
    fn close(&mut self, context: &mut Context) {
        self.rows = None;
        self.staged_rows = None;
        self.clear_index(context);
        if self.answer.take().is_some() {
            context.hide_answers();
        }
        self.seal(context);
    }

    fn seal(&mut self, context: &mut Context) {
        if let Held::Open(unsent) = &self.unsent
            && unsent.edits() > 0
        {
            let edits = unsent.edits();
            self.unsent = Held::Sealed { edits };
            context.effects.push(Effect::Seal {
                space: context.space.clone(),
                edits,
            });
        }
    }

    pub(crate) fn unseal(&mut self, unsent: Box<Unsent>, context: &mut Context) {
        if !matches!(self.unsent, Held::Sealed { .. }) || !self.may_write() {
            return;
        }
        self.unsent = Held::Open(unsent);
        self.rebase_draft(context);
        if self.round.is_none() {
            self.round = Some(Round::only_unsent());
            self.advance(context);
        }
    }

    fn clear_index(&mut self, context: &mut Context) {
        self.staged_index = None;
        if self.index.take().is_some() {
            self.answer = None;
            context.erase(EraseTarget::Index, 0);
            context.hide_answers();
        }
    }

    // ---- Answers on screen ----

    pub(crate) fn show_answer(&mut self, evidence: Revision, context: &mut Context) {
        let Some(rows) = self.readable(context.env.now) else {
            return;
        };
        let is_newer = rows.evidence != evidence;
        self.answer = Some(Answer {
            features: rows.features.clone(),
            evidence,
        });
        context.effects.push(Effect::ShowAnswer {
            space: context.space.clone(),
        });
        if is_newer {
            self.sync(context);
        }
    }

    pub(crate) fn see_evidence(&mut self, evidence: &Revision, context: &mut Context) {
        if self
            .answer
            .as_ref()
            .is_some_and(|a| a.evidence != *evidence)
        {
            self.answer = None;
            context.hide_answers();
        }
        if self
            .rows
            .as_ref()
            .is_none_or(|rows| rows.evidence != *evidence)
        {
            self.sync(context);
        }
    }

    // ---- Unsent edits ----

    fn may_write(&self) -> bool {
        let rows = self.rows.as_ref();
        rows.is_some_and(|rows| rows.features.contains(&Feature::Goals))
    }

    pub(crate) fn change_unsent(
        &mut self,
        context: &mut Context,
        change: impl FnOnce(&Rows, &mut Unsent, &Env) -> Result<(), RefusedEvent>,
    ) -> Result<(), RefusedEvent> {
        let rows = self
            .readable(context.env.now)
            .ok_or(RefusedEvent::NotReadable)?;
        if !rows.features.contains(&Feature::Goals) {
            return Err(RefusedEvent::NotAllowed);
        }
        let Held::Open(unsent) = &self.unsent else {
            return Err(RefusedEvent::NotReadable);
        };
        let mut changed = Unsent::clone(unsent);
        change(rows, &mut changed, context.env)?;
        if changed != **unsent {
            self.unsent = Held::Open(Box::new(changed));
            self.store_unsent(context);
        }
        Ok(())
    }

    fn store_unsent(&self, context: &mut Context) {
        if let Held::Open(unsent) = &self.unsent {
            match unsent.edits() {
                0 => context.erase(EraseTarget::Unsent, 0),
                edits => context.store(StoredPart::Unsent {
                    edits,
                    unsent: unsent.clone(),
                }),
            }
        }
    }

    pub(crate) fn edit_draft(
        &mut self,
        text: String,
        context: &mut Context,
    ) -> Result<(), RefusedEvent> {
        self.change_unsent(context, |rows, unsent, env| {
            match &mut unsent.draft {
                Some(draft) if draft.content() == text => {}
                Some(draft) => draft.edit(text, env.id.clone()),
                None => unsent.draft = Some(DraftEdit::new(&rows.draft, text, env.id.clone())),
            }
            drop_settled(unsent);
            Ok(())
        })
    }

    pub(crate) fn resolve_draft(
        &mut self,
        head: &Revision,
        resolution: Resolution,
        context: &mut Context,
    ) -> Result<(), RefusedEvent> {
        self.change_unsent(context, |_, unsent, env| {
            let draft = unsent
                .draft
                .as_mut()
                .filter(|draft| {
                    draft.onto.revision == *head && matches!(draft.merge, MergeState::Conflicted(_))
                })
                .ok_or(RefusedEvent::NoConflict)?;
            draft
                .resolve(resolution, env.id.clone())
                .map_err(RefusedEvent::Merge)?;
            drop_settled(unsent);
            Ok(())
        })
    }

    pub(crate) fn forget_merge(&mut self, context: &mut Context) {
        if let Some(rows) = &mut self.rows
            && rows.last_merge.take().is_some()
        {
            self.store_rows(context);
        }
    }

    pub(crate) fn queue_goal(
        &mut self,
        new: NewGoal,
        context: &mut Context,
    ) -> Result<(), RefusedEvent> {
        if let Some(id) = &new.replaces {
            self.is_free(id)?;
        }
        let space = context.space;
        self.change_unsent(context, |rows, unsent, env| {
            outbox::queue(&mut unsent.goals, new, env.id.clone(), space, rows)
        })
    }

    pub(crate) fn discard_goal(
        &mut self,
        id: &RequestId,
        context: &mut Context,
    ) -> Result<(), RefusedEvent> {
        self.is_free(id)?;
        self.change_unsent(context, |_, unsent, _| {
            let before = unsent.goals.len();
            unsent.goals.retain(|item| item.goal.request_id != *id);
            if unsent.goals.len() == before {
                return Err(RefusedEvent::Gone);
            }
            Ok(())
        })
    }

    /// The server may accept a goal at any moment while it is being sent.
    fn is_free(&self, id: &RequestId) -> Result<(), RefusedEvent> {
        match self.round.as_ref().and_then(|round| round.call.as_ref()) {
            Some(Call::SubmitGoal(sending)) if sending == id => Err(RefusedEvent::Busy),
            _ => Ok(()),
        }
    }

    fn rebase_draft(&mut self, context: &mut Context) {
        let (Some(rows), Held::Open(unsent)) = (&self.rows, &mut self.unsent) else {
            return;
        };
        let before = unsent.draft.clone();
        if let Some(draft) = &mut unsent.draft {
            draft.rebase(&rows.draft, context.env.id.clone());
        }
        drop_settled(unsent);
        if unsent.draft != before {
            self.store_unsent(context);
        }
    }

    // ---- Exchange with the server ----

    pub(crate) fn sync(&mut self, context: &mut Context) {
        match &mut self.round {
            Some(round) => round.again = true,
            None => {
                self.round = Some(Round::full());
                self.advance(context);
            }
        }
    }

    /// Sends the next request of the round, or ends it.
    fn advance(&mut self, context: &mut Context) {
        let Some((call, action)) = self.next_request(context) else {
            let Some(round) = self.round.take() else {
                return;
            };
            if round.again && !round.retry {
                return self.sync(context);
            }
            return self.end_round(round.retry, context);
        };
        if let Some(round) = &mut self.round {
            round.call = Some(call);
        }
        context.effects.push(Effect::Send {
            epoch: self.epoch,
            command: Command {
                space: context.space.clone(),
                action,
            },
        });
    }

    fn end_round(&mut self, retry: bool, context: &mut Context) {
        self.round = None;
        context.effects.push(Effect::SyncEnded {
            space: context.space.clone(),
            retry,
        });
    }

    fn next_request(&mut self, context: &mut Context) -> Option<(Call, Action)> {
        let round = self.round.as_mut()?;
        if round.rows_due {
            let staged = self.staged_rows.as_ref().map(|staged| &staged.cursor);
            let cursor = staged
                .or(self.rows.as_ref().map(|rows| &rows.cursor))
                .cloned();
            return Some((Call::Delta, Action::Delta { cursor }));
        }
        if let Some(save) = self.next_save(context) {
            return Some((Call::SaveDraft, Action::SaveDraft(save)));
        }
        let round = self.round.as_mut()?;
        if let Held::Open(unsent) = &self.unsent
            && let Some(item) = unsent
                .goals
                .iter()
                .find(|item| !round.tried.contains(&item.goal.request_id))
        {
            let id = item.goal.request_id.clone();
            round.tried.insert(id.clone());
            return Some((Call::SubmitGoal(id), Action::SubmitGoal(item.goal.clone())));
        }
        if round.rows_stale {
            round.rows_stale = false;
            round.rows_due = true;
            return self.next_request(context);
        }
        let rows = self.rows.as_ref()?;
        if round.index_due && rows.period() > 0 && allows_offline_search(&rows.features) {
            let staged = self.staged_index.as_ref().map(|staged| &staged.cursor);
            let cursor = staged
                .or(self.index.as_ref().map(|index| &index.cursor))
                .cloned();
            return Some((Call::IndexDelta, Action::IndexDelta { cursor }));
        }
        None
    }

    fn next_save(&mut self, context: &mut Context) -> Option<orbit_types::SaveDraft> {
        let round = self.round.as_mut()?;
        let Held::Open(unsent) = &mut self.unsent else {
            return None;
        };
        let draft = unsent.draft.as_mut()?;
        if round.saves_left == 0 {
            return None;
        }
        let save = draft.next_save()?;
        round.saves_left -= 1;
        if draft.sent.is_none() {
            draft.sent = Some(save.clone());
            self.store_unsent(context);
        }
        Some(save)
    }

    pub(crate) fn receive(&mut self, reply: Reply, context: &mut Context) -> Outcome {
        let Some(call) = self.round.as_mut().and_then(|round| round.call.take()) else {
            return Outcome::Continue;
        };
        self.online = reply != Reply::Failed(Failure::Lost);
        let outcome = match (call, reply) {
            (Call::Delta, Reply::Delta(page)) => match self.receive_rows(*page, context) {
                Ok(outcome) => outcome,
                Err(failure) => self.fail(Call::Delta, failure, context),
            },
            (Call::IndexDelta, Reply::IndexDelta(page)) => {
                match self.receive_index(*page, context) {
                    Ok(()) => Outcome::Continue,
                    Err(failure) => self.fail(Call::IndexDelta, failure, context),
                }
            }
            (Call::SaveDraft, Reply::Saved(head)) => {
                self.saved(head, context);
                Outcome::Continue
            }
            (Call::SubmitGoal(id), Reply::Submitted(Submitted { id: accepted }))
                if id == accepted =>
            {
                self.submitted(&id, context);
                Outcome::Continue
            }
            (call, Reply::Failed(failure)) => self.fail(call, failure, context),
            // An answer to something else, for example another goal.
            (call, _) => self.fail(call, Failure::Unreadable, context),
        };
        if !matches!(outcome, Outcome::Revoked) && self.round.is_some() {
            self.advance(context);
        }
        outcome
    }

    fn receive_rows(&mut self, page: DeltaPage, context: &mut Context) -> Result<Outcome, Failure> {
        if page.person != *context.person {
            return Err(Failure::Unreadable);
        }
        if matches!(context.space, Space::Team(team) if !page.teams.contains(team)) {
            return Ok(Outcome::Revoked);
        }
        let changes = Page {
            reset: page.reset,
            cursor: page.cursor.clone(),
            more: page.more,
            upserts: page
                .upserts
                .iter()
                .map(|row| (row.key.clone(), row.clone()))
                .collect(),
            deleted: page.deleted.clone(),
        };
        let staged = match stage(&mut self.staged_rows, changes, self.rows.is_some()) {
            Progress::More => return Ok(Outcome::Continue),
            Progress::Invalid => return Err(Failure::Unreadable),
            Progress::Complete(staged) => staged,
        };
        if let Some(round) = &mut self.round {
            round.rows_due = false;
        }
        let before = self.rows.take();
        let was_stored = before.as_ref().is_some_and(|rows| rows.period() > 0);
        let index_survives = !page.agenda_incomplete
            || before.as_ref().is_some_and(|before| {
                before.agenda_incomplete
                    && before.evidence == page.evidence
                    && page.features.is_superset(&before.features)
            });
        let (mut rows, last_merge) =
            before.map_or_else(Default::default, |before| (before.rows, before.last_merge));
        staged.apply(&mut rows);
        let has_goals = page.features.contains(&Feature::Goals);
        if !page.features.contains(&Feature::Read) {
            rows.clear();
        }
        if !has_goals {
            rows.retain(|_, row| row.collection != Collection::Goals);
        }
        let rows = Rows {
            validated: context.env.now,
            cursor: page.cursor,
            rows,
            teams: page.teams.clone(),
            features: page.features,
            limits: page.limits,
            evidence: page.evidence,
            draft: page.draft,
            zone: page.zone,
            targets: page.targets,
            agenda_incomplete: page.agenda_incomplete,
            last_merge: last_merge.filter(|_| has_goals),
        };
        if self.answer.as_ref().is_some_and(|answer| {
            answer.evidence != rows.evidence
                || !has_goals
                || !rows.features.contains(&Feature::Read)
                || !rows.features.is_superset(&answer.features)
        }) {
            self.answer = None;
            context.hide_answers();
        }
        let is_kept = rows.period() > 0;
        if !is_kept || !index_survives || !allows_offline_search(&rows.features) {
            self.clear_index(context);
        }
        self.rows = Some(rows);
        if is_kept {
            self.store_rows(context);
        } else if was_stored {
            context.erase(EraseTarget::Rows, 0);
        }
        if !has_goals {
            let lost = std::mem::take(&mut self.unsent).edits();
            if lost > 0 {
                context.erase(EraseTarget::Unsent, lost);
            }
        } else if matches!(self.unsent, Held::Sealed { .. }) {
            context.effects.push(Effect::Unseal {
                space: context.space.clone(),
                epoch: self.epoch,
            });
        } else {
            self.rebase_draft(context);
        }
        Ok(Outcome::Members(page.teams))
    }

    fn store_rows(&self, context: &mut Context) {
        if let Some(rows) = self.rows.as_ref().filter(|rows| rows.period() > 0) {
            context.store(StoredPart::Rows(Box::new(rows.clone())));
        }
    }

    fn receive_index(&mut self, page: IndexPage, context: &mut Context) -> Result<(), Failure> {
        let partial = page.partial;
        let changes = Page {
            reset: page.reset,
            cursor: page.cursor,
            more: page.more,
            upserts: page
                .upserts
                .into_iter()
                .map(|document| (document.id.clone(), document))
                .collect(),
            deleted: page.deleted,
        };
        let staged = match stage(&mut self.staged_index, changes, self.index.is_some()) {
            Progress::More => return Ok(()),
            Progress::Invalid => return Err(Failure::Unreadable),
            Progress::Complete(staged) => staged,
        };
        if let Some(round) = &mut self.round {
            round.index_due = false;
        }
        let Some(rows) = &self.rows else {
            return Ok(());
        };
        let offline_seconds = rows.limits.offline_seconds;
        let (mut documents, revision, had_index) = match self.index.take() {
            Some(index) => (index.documents, index.revision, true),
            None => (BTreeMap::new(), 0, false),
        };
        let cursor = staged.cursor.clone();
        let replaced = staged.apply(&mut documents);
        if had_index && replaced {
            self.answer = None;
            context.hide_answers();
        }
        let index = Index {
            updated: context.env.now,
            offline_seconds,
            revision: revision + u64::from(replaced),
            cursor,
            partial,
            documents,
        };
        context.store(StoredPart::Index(Box::new(index.clone())));
        self.index = Some(index);
        Ok(())
    }

    fn saved(&mut self, head: DraftHead, context: &mut Context) {
        let Some(rows) = &mut self.rows else {
            return;
        };
        let draft = match &mut self.unsent {
            Held::Open(unsent) => &mut unsent.draft,
            Held::Sealed { .. } => return,
        };
        let Some((edit, sent)) = draft
            .as_mut()
            .and_then(|edit| edit.sent.take().map(|sent| (edit, sent)))
        else {
            // The person discarded the edit while it was being sent.
            if let Some(round) = &mut self.round {
                round.rows_stale = true;
            }
            return;
        };
        if rows.draft.revision == sent.expected {
            rows.draft = head.clone();
        } else if rows.draft.revision != head.revision
            && let Some(round) = &mut self.round
        {
            round.rows_stale = true;
        }
        if edit.request_id == sent.request_id {
            if let MergeState::Merged(merged) | MergeState::Resolved { merged, .. } = &edit.merge {
                rows.last_merge = Some(LastMerge {
                    mine: edit.text.clone(),
                    theirs: edit.onto.text.clone(),
                    notices: merged.notices.clone(),
                });
            }
            *draft = None;
        } else {
            edit.continue_from(head);
            edit.rebase(&rows.draft, context.env.id.clone());
        }
        if let Held::Open(unsent) = &mut self.unsent {
            drop_settled(unsent);
        }
        self.store_rows(context);
        self.store_unsent(context);
    }

    fn submitted(&mut self, id: &RequestId, context: &mut Context) {
        if let Held::Open(unsent) = &mut self.unsent {
            unsent.goals.retain(|item| item.goal.request_id != *id);
            self.store_unsent(context);
        }
        if let Some(round) = &mut self.round {
            round.rows_stale = true;
        }
    }

    fn fail(&mut self, call: Call, failure: Failure, context: &mut Context) -> Outcome {
        use ErrorCode::{Conflict, Denied, Invalid, RateLimited, SignInRequired, Unavailable};
        match failure {
            Failure::Lost => {
                self.go_offline(context);
                self.end_round(true, context);
            }
            Failure::Refused(Unavailable | RateLimited) => self.end_round(true, context),
            Failure::Refused(SignInRequired) => {
                context.effects.push(Effect::SignInRequired);
                self.end_round(false, context);
            }
            Failure::Unreadable => self.skip(call),
            Failure::Refused(code @ (Denied | Conflict | Invalid)) => match call {
                Call::Delta if code == Denied => return Outcome::Revoked,
                Call::IndexDelta if code == Denied => {
                    self.clear_index(context);
                    if let Some(round) = &mut self.round {
                        round.index_due = false;
                    }
                }
                Call::Delta | Call::IndexDelta => self.skip(call),
                Call::SaveDraft => self.save_refused(code, context),
                Call::SubmitGoal(id) => self.goal_refused(&id, code, context),
            },
        }
        Outcome::Continue
    }

    /// Gives up on one request and continues with the others.
    fn skip(&mut self, call: Call) {
        let Some(round) = &mut self.round else {
            return;
        };
        round.retry = true;
        match call {
            // Nothing else is safe to send without knowing the current rights.
            Call::Delta => {
                self.staged_rows = None;
                round.rows_due = false;
                round.index_due = false;
                round.saves_left = 0;
                if let Held::Open(unsent) = &self.unsent {
                    let ids = unsent.goals.iter().map(|item| &item.goal.request_id);
                    round.tried.extend(ids.cloned());
                }
            }
            Call::IndexDelta => {
                self.staged_index = None;
                round.index_due = false;
            }
            Call::SaveDraft => round.saves_left = 0,
            Call::SubmitGoal(_) => {}
        }
    }

    fn save_refused(&mut self, code: ErrorCode, context: &mut Context) {
        let Some(round) = &mut self.round else {
            return;
        };
        if code == ErrorCode::Conflict {
            round.rows_due = true;
            round.retry |= round.saves_left == 0;
        } else {
            round.saves_left = 0;
            round.rows_stale |= code == ErrorCode::Denied;
        }
        if let Held::Open(unsent) = &mut self.unsent
            && let Some(draft) = &mut unsent.draft
        {
            draft.sent = None;
            draft.refused = (code != ErrorCode::Conflict).then_some(code);
            self.store_unsent(context);
        }
        self.hide_if_denied(code, context);
    }

    fn goal_refused(&mut self, id: &RequestId, code: ErrorCode, context: &mut Context) {
        if let Held::Open(unsent) = &mut self.unsent
            && let Some(item) = outbox::find(&mut unsent.goals, id)
            && item.refused != Some(code)
        {
            item.refused = Some(code);
            self.store_unsent(context);
        }
        if code == ErrorCode::Denied
            && let Some(round) = &mut self.round
        {
            round.rows_stale = true;
        }
        self.hide_if_denied(code, context);
    }

    /// Rows that are not kept offline are only as good as the last answer. After a denial they
    /// stay away until the server sends them again.
    fn hide_if_denied(&mut self, code: ErrorCode, context: &mut Context) {
        if code == ErrorCode::Denied && self.rows.as_ref().is_some_and(|rows| rows.period() == 0) {
            self.rows = None;
            if self.answer.take().is_some() {
                context.hide_answers();
            }
        }
    }
}

fn drop_settled(unsent: &mut Unsent) {
    if unsent.draft.as_ref().is_some_and(DraftEdit::is_settled) {
        unsent.draft = None;
    }
}
