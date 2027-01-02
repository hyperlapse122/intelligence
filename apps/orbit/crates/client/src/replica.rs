use crate::{
    message::*,
    outbox,
    reduce::take_epoch,
    reply::{Failure, Reply},
    state::*,
    sync::{Call, OpenCall, Page, Progress, Round, Staged, stage},
};
use orbit_rules::feature::allows_offline_search;
use orbit_types::{
    Action, Command, DeltaPage, DraftHead, ErrorCode, Feature, IndexPage, PersonId, RequestId,
    Revision, Space, SubmitGoal, Submitted, TeamId,
};
use std::collections::{BTreeMap, BTreeSet};

/// What one event works with, apart from the replica.
pub(crate) struct Context<'a> {
    pub space: &'a Space,
    pub person: &'a PersonId,
    pub env: &'a Env,
    pub effects: &'a mut Vec<Effect>,
    pub next_epoch: &'a mut u64,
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

    fn show_answer(&mut self) {
        self.effects.push(Effect::ShowAnswer {
            space: self.space.clone(),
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

    /// Closes what may no longer be read.
    pub(crate) fn expire(&mut self, context: &mut Context) {
        let now = context.env.now;
        let is_over = |rows: &Rows| rows.period() > 0 && now >= rows.deadline();
        if self.rows.as_ref().is_some_and(is_over) {
            self.close(context);
            context.erase(EraseTarget::Rows, 0);
            return self.end_round(true, context);
        }
        if self.index_deadline().is_some_and(|end| now >= end) {
            self.clear_index(context);
        }
        let is_late = |end: Option<i64>| end.is_some_and(|end| now >= end);
        if is_late(self.staged_rows.as_ref().and_then(Staged::deadline)) {
            self.staged_rows = None;
            self.stop_call(&Call::Delta, context);
        }
        if is_late(self.staged_index.as_ref().and_then(Staged::deadline)) {
            self.staged_index = None;
            self.stop_call(&Call::IndexDelta, context);
        }
        // A start without readable rows has nothing that could confirm the unsent edits.
        if self.rows.is_none() && !self.online {
            self.seal(context);
        }
    }

    /// The next page would continue pages that are gone. Its answer will find no request, so it
    /// counts as lost now.
    fn stop_call(&mut self, call: &Call, context: &mut Context) {
        let open = self.round.as_ref().and_then(|round| round.open.as_ref());
        if open.is_some_and(|open| open.call == *call) {
            self.go_offline(true, context);
            self.end_round(true, context);
        }
    }

    /// The server did not answer. Without an offline period, data is only shown while it does.
    pub(crate) fn go_offline(&mut self, retry: bool, context: &mut Context) {
        self.online = false;
        let staged = self.staged_rows.as_ref();
        // After a denial the edits are still open while nothing confirms them.
        let is_hidden =
            self.rows.is_none() && matches!(&self.unsent, Held::Open(unsent) if !unsent.is_empty());
        if self.rows.as_ref().is_some_and(|rows| rows.period() == 0)
            || staged.is_some_and(|staged| staged.deadline().is_none())
            || is_hidden
        {
            self.close(context);
            self.end_round(retry, context);
        }
    }

    /// Forgets the downloaded data and hides the unsent edits. What was asked before is dropped.
    fn close(&mut self, context: &mut Context) {
        self.rows = None;
        self.staged_rows = None;
        self.clear_index(context);
        self.drop_answer(context);
        self.seal(context);
        self.epoch = take_epoch(context.next_epoch);
    }

    fn seal(&mut self, context: &mut Context) {
        if let Held::Open(unsent) = &self.unsent
            && !unsent.is_empty()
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
            self.index_ended(context);
        }
    }

    fn index_ended(&mut self, context: &mut Context) {
        self.answer = None;
        context.erase(EraseTarget::Index, 0);
        context.hide_answers();
    }

    // ---- Answers ----

    fn drop_answer(&mut self, context: &mut Context) {
        if self.answer.take().is_some() {
            context.hide_answers();
        }
    }

    /// Revisions have no order, so an answer with other evidence than the rows can be newer or
    /// older. Only a delta can tell.
    pub(crate) fn take_answer(&mut self, evidence: Revision, context: &mut Context) {
        let Some(rows) = self.readable(context.env.now) else {
            return;
        };
        let is_shown = rows.evidence == evidence && !self.is_evidence_open;
        if is_shown {
            self.answer = Some(Answer { evidence, is_shown });
            context.show_answer();
        } else {
            self.drop_answer(context);
            self.answer = Some(Answer { evidence, is_shown });
            context.effects.push(Effect::HoldAnswer {
                space: context.space.clone(),
            });
            self.sync(context);
        }
    }

    pub(crate) fn see_evidence(&mut self, evidence: &Revision, context: &mut Context) {
        let is_old = |answer: &Answer| answer.is_shown && answer.evidence != *evidence;
        if self.answer.as_ref().is_some_and(is_old) {
            self.drop_answer(context);
        }
        let rows = self.rows.as_ref();
        if rows.is_none_or(|rows| rows.evidence != *evidence) {
            self.is_evidence_open = true;
            self.sync(context);
        }
    }

    /// The rows are new. Shows or drops the answer that waited for them.
    fn check_answer(&mut self, context: &mut Context) {
        // Somebody asked for another delta while this one was on its way, so it may be too old
        // to say anything about newer evidence.
        let is_latest = self.round.as_ref().is_none_or(|round| !round.again);
        if is_latest {
            self.is_evidence_open = false;
        }
        let (Some(rows), Some(answer)) = (&self.rows, &mut self.answer) else {
            return;
        };
        if answer.evidence != rows.evidence {
            if answer.is_shown || is_latest {
                self.drop_answer(context);
            }
        } else if !answer.is_shown && !self.is_evidence_open {
            answer.is_shown = true;
            context.show_answer();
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
            if unsent.is_empty() {
                context.erase(EraseTarget::Unsent, 0);
            } else {
                context.store(StoredPart::Unsent {
                    edits: unsent.edits(),
                    unsent: unsent.clone(),
                });
            }
        }
    }

    /// Applies a change that no event of the person caused, and stores it. The server's answer to
    /// a save or a goal counts whether or not the rows are readable, so the change gets the newest
    /// known draft only when there is one.
    fn update_unsent(
        &mut self,
        context: &mut Context,
        change: impl FnOnce(Option<&DraftHead>, &mut Unsent, RequestId),
    ) {
        let Held::Open(unsent) = &mut self.unsent else {
            return;
        };
        let before = unsent.clone();
        let newest = self.rows.as_ref().map(|rows| &rows.draft);
        change(newest, unsent, context.env.id.clone());
        if *unsent != before {
            self.store_unsent(context);
        }
    }

    fn rebase_draft(&mut self, context: &mut Context) {
        self.update_unsent(context, |newest, unsent, id| {
            if let Some(newest) = newest {
                unsent.rebase_draft(newest, id);
            }
        });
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
            let Some(Round { again, retry, .. }) = self.round else {
                return;
            };
            if again && !retry {
                self.round = None;
                return self.sync(context);
            }
            return self.end_round(retry, context);
        };
        let id = self.next_call;
        self.next_call += 1;
        if let Some(round) = &mut self.round {
            round.open = Some(OpenCall { id, call });
        }
        context.effects.push(Effect::Send {
            epoch: self.epoch,
            call: id,
            command: Command {
                space: context.space.clone(),
                action,
            },
        });
    }

    fn end_round(&mut self, retry: bool, context: &mut Context) {
        if self.round.take().is_some() {
            context.effects.push(Effect::SyncEnded {
                space: context.space.clone(),
                retry,
            });
        }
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
        if let Some(goal) = self.next_goal(context) {
            let call = Call::SubmitGoal(goal.request_id.clone());
            return Some((call, Action::SubmitGoal(goal)));
        }
        let round = self.round.as_mut()?;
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
        if round.saves_left == 0 {
            return None;
        }
        let (save, is_new) = unsent.send_draft()?;
        round.saves_left -= 1;
        if is_new {
            self.store_unsent(context);
        }
        Some(save)
    }

    fn next_goal(&mut self, context: &mut Context) -> Option<SubmitGoal> {
        let round = self.round.as_mut()?;
        let Held::Open(unsent) = &mut self.unsent else {
            return None;
        };
        let item = unsent.goals.iter_mut().find(|item| {
            item.refused != Some(ErrorCode::Invalid) && !round.tried.contains(&item.goal.request_id)
        })?;
        round.tried.insert(item.goal.request_id.clone());
        let goal = item.goal.clone();
        if !std::mem::replace(&mut item.is_sent, true) {
            self.store_unsent(context);
        }
        Some(goal)
    }

    pub(crate) fn receive(&mut self, id: u64, reply: Reply, context: &mut Context) -> Outcome {
        let open = self.round.as_mut().map(|round| &mut round.open);
        let open = open.and_then(|open| open.take_if(|open| open.id == id));
        let Some(OpenCall { call, .. }) = open else {
            return Outcome::Continue;
        };
        self.online = true;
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
        let was_stored = self.rows.as_ref().is_some_and(|rows| rows.period() > 0);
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
            received: context.env.now,
            offline_seconds: page.limits.offline_seconds,
        };
        let progress = stage(&mut self.staged_rows, changes, self.rows.is_some());
        let has_less = self.end_rights(&page, context);
        let staged = match progress {
            Progress::More => {
                if has_less {
                    self.store_rows(was_stored, context);
                    // A shorter offline period can be over already.
                    self.expire(context);
                }
                return Ok(Outcome::Members(page.teams));
            }
            Progress::Invalid => return Err(Failure::Unreadable),
            Progress::Complete(staged) => staged,
        };
        if let Some(round) = &mut self.round {
            round.rows_due = false;
        }
        let before = self.rows.take();
        let index_survives = !page.agenda_incomplete
            || before
                .as_ref()
                .is_some_and(|before| before.agenda_incomplete && before.evidence == page.evidence);
        let mut rows = before.map_or_else(BTreeMap::new, |before| before.rows);
        staged.apply(&mut rows);
        self.rows = Some(Rows {
            validated: context.env.now,
            cursor: page.cursor,
            rows,
            teams: page.teams.clone(),
            features: page.features.clone(),
            limits: page.limits,
            evidence: page.evidence,
            draft: page.draft,
            zone: page.zone,
            targets: page.targets,
            agenda_incomplete: page.agenda_incomplete,
        });
        // The page itself can hold more than its features allow.
        self.keep_allowed(&page.features);
        if !index_survives {
            self.clear_index(context);
        }
        self.check_answer(context);
        self.store_rows(was_stored, context);
        if matches!(self.unsent, Held::Sealed { .. }) {
            context.effects.push(Effect::Unseal {
                space: context.space.clone(),
                epoch: self.epoch,
            });
        } else {
            self.rebase_draft(context);
        }
        Ok(Outcome::Members(page.teams))
    }

    /// Applies what a page takes away, also when more pages follow. What it grants comes with the
    /// complete rows. Returns whether the rows lost something.
    fn end_rights(&mut self, page: &DeltaPage, context: &mut Context) -> bool {
        let ended = self.keep_allowed(&page.features);
        let (mut has_fewer_teams, mut is_shorter) = (false, false);
        if let Some(rows) = &mut self.rows {
            has_fewer_teams = !page.teams.is_superset(&rows.teams);
            rows.teams = page.teams.clone();
            let period = &mut rows.limits.offline_seconds;
            is_shorter = page.limits.offline_seconds < *period;
            *period = page.limits.offline_seconds.min(*period);
        }
        if ended.answer {
            context.hide_answers();
        }
        if ended.feature || has_fewer_teams {
            self.drop_answer(context);
            self.epoch = take_epoch(context.next_epoch);
        }
        if ended.index {
            self.index_ended(context);
        }
        if page.limits.offline_seconds == 0 || (ended.feature && page.agenda_incomplete) {
            self.clear_index(context);
        }
        if let Some(lost) = ended.unsent {
            context.erase(EraseTarget::Unsent, lost);
        }
        ended.feature || has_fewer_teams || is_shorter
    }

    /// Without an offline period nothing stays on the device.
    fn store_rows(&self, was_stored: bool, context: &mut Context) {
        match self.rows.as_ref() {
            Some(rows) if rows.period() > 0 => {
                context.store(StoredPart::Rows(Box::new(rows.clone())));
            }
            _ if was_stored => context.erase(EraseTarget::Rows, 0),
            _ => {}
        }
    }

    fn receive_index(&mut self, page: IndexPage, context: &mut Context) -> Result<(), Failure> {
        let Some(rows) = &self.rows else {
            return Ok(());
        };
        let offline_seconds = rows.limits.offline_seconds;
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
            received: context.env.now,
            offline_seconds,
        };
        let staged = match stage(&mut self.staged_index, changes, self.index.is_some()) {
            Progress::More => return Ok(()),
            Progress::Invalid => return Err(Failure::Unreadable),
            Progress::Complete(staged) => staged,
        };
        if let Some(round) = &mut self.round {
            round.index_due = false;
        }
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
        let Held::Open(unsent) = &self.unsent else {
            return;
        };
        let Some(sent) = unsent.sent_draft() else {
            // The person discarded the edit while it was on its way.
            if let Some(round) = &mut self.round {
                round.rows_stale = true;
            }
            return;
        };
        if let Some(rows) = &mut self.rows
            && sent.change.onto.revision == rows.draft.revision
        {
            rows.draft = head.clone();
            self.store_rows(false, context);
        }
        self.update_unsent(context, |newest, unsent, id| {
            let newest = newest.unwrap_or(&head).clone();
            unsent.draft_saved(head, &newest, &id);
        });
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
        let needs_sign_in = failure == Failure::Refused(SignInRequired);
        if needs_sign_in {
            context.effects.push(Effect::SignInRequired);
        }
        if !matches!(failure, Failure::Refused(Denied | Conflict | Invalid)) {
            self.go_offline(!needs_sign_in, context);
        }
        match failure {
            Failure::Lost | Failure::Refused(Unavailable | RateLimited) => {
                self.end_round(true, context);
            }
            Failure::Refused(SignInRequired) => self.end_round(false, context),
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
        if let Some(round) = &mut self.round {
            match code {
                ErrorCode::Conflict => {
                    round.rows_due = true;
                    round.retry |= round.saves_left == 0;
                }
                ErrorCode::Denied => {
                    round.saves_left = 0;
                    round.rows_stale = true;
                }
                _ => {}
            }
        }
        self.update_unsent(context, |newest, unsent, id| {
            unsent.draft_refused(code, newest, id);
        });
        self.hide_if_denied(code, context);
    }

    fn goal_refused(&mut self, id: &RequestId, code: ErrorCode, context: &mut Context) {
        self.update_unsent(context, |_, unsent, _| {
            if let Some(item) = outbox::find(&mut unsent.goals, id) {
                item.is_sent = false;
                item.refused = Some(code);
            }
        });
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
            self.drop_answer(context);
            // Without these rows nothing could tell which rights an earlier question had.
            self.epoch = take_epoch(context.next_epoch);
        }
    }
}
