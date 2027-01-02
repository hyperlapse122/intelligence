use crate::{
    message::*,
    outbox::{self, NewGoal},
    replica::{Context, Outcome},
    state::*,
};
use orbit_types::{PersonId, Space, TeamId};
use std::collections::BTreeSet;

/// Applies one event. A space whose lease ended is closed first, whatever the event is.
pub fn reduce(mut client: Client, event: Event, env: &Env) -> (Client, Vec<Effect>) {
    let mut effects = Vec::new();
    expire(&mut client, env, &mut effects);
    match event {
        Event::SignedIn { person, saved } => sign_in(&mut client, person, saved, &mut effects),
        Event::SignedOut => erase_account(&mut client, &mut effects),
        event => route(&mut client, event, env, &mut effects),
    }
    // Data that was just restored may be too old to show.
    expire(&mut client, env, &mut effects);
    (client, effects)
}

fn sign_in(client: &mut Client, person: PersonId, saved: Option<Saved>, effects: &mut Vec<Effect>) {
    if client.account.as_ref().is_some_and(|a| a.person == person) {
        return;
    }
    erase_account(client, effects);
    let mut account = Account {
        person,
        spaces: [(
            Space::Personal,
            Replica::new(take_epoch(&mut client.next_epoch)),
        )]
        .into(),
    };
    match saved {
        Some(saved) if saved.person == account.person => {
            for (space, saved) in saved.spaces {
                let restored = Replica {
                    rows: saved.rows,
                    index: saved.index,
                    unsent: saved.unsent,
                    ..Replica::new(take_epoch(&mut client.next_epoch))
                };
                account.spaces.insert(space, restored);
            }
        }
        Some(other) => effects.push(Effect::Erase {
            target: EraseTarget::Account,
            lost_edits: other.spaces.values().map(|s| s.unsent.edits()).sum(),
        }),
        None => {}
    }
    client.account = Some(account);
}

fn erase_account(client: &mut Client, effects: &mut Vec<Effect>) {
    if let Some(account) = client.account.take() {
        for (space, replica) in &account.spaces {
            hide_answer(space, replica, effects);
        }
        effects.push(Effect::Erase {
            target: EraseTarget::Account,
            lost_edits: account.spaces.values().map(|r| r.unsent.edits()).sum(),
        });
    }
}

fn hide_answer(space: &Space, replica: &Replica, effects: &mut Vec<Effect>) {
    // Results of the offline index are on screen without an answer of the server.
    if replica.answer.is_some() || replica.index.is_some() {
        effects.push(Effect::HideAnswers {
            space: space.clone(),
        });
    }
}

fn expire(client: &mut Client, env: &Env, effects: &mut Vec<Effect>) {
    for_each(client, env, effects, Replica::expire);
}

fn route(client: &mut Client, event: Event, env: &Env, effects: &mut Vec<Effect>) {
    let (space, epoch) = match &event {
        Event::SignedIn { .. } | Event::SignedOut | Event::Tick => return,
        Event::ConnectionLost => {
            return for_each(client, env, effects, |replica, context| {
                replica.go_offline(true, context);
            });
        }
        Event::Sync { space: None } => return for_each(client, env, effects, Replica::sync),
        Event::Sync { space: Some(space) } => (space.clone(), None),
        Event::Reply { space, epoch, .. }
        | Event::Unsealed { space, epoch, .. }
        | Event::Answered { space, epoch, .. }
        | Event::EvidenceSeen { space, epoch, .. } => (space.clone(), Some(*epoch)),
        Event::EditDraft { space, .. }
        | Event::ResolveDraft { space, .. }
        | Event::DiscardDraft { space }
        | Event::MergeSeen { space, .. }
        | Event::QueueGoal { space, .. }
        | Event::DiscardGoal { space, .. } => (space.clone(), None),
    };
    let is_sync = matches!(event, Event::Sync { .. });
    let Client {
        account: Some(account),
        next_epoch,
    } = client
    else {
        return refuse_unknown(space, epoch, effects);
    };
    if is_sync && !account.spaces.contains_key(&space) {
        let replica = Replica::new(take_epoch(next_epoch));
        account.spaces.insert(space.clone(), replica);
    }
    let mut context = Context {
        next_epoch,
        space: &space,
        person: &account.person,
        env,
        effects,
    };
    let Some(replica) = account.spaces.get_mut(&space) else {
        return refuse_unknown(space, epoch, effects);
    };
    if epoch.is_some_and(|epoch| epoch != replica.epoch) {
        return;
    }
    let outcome = match event {
        Event::Reply { call, reply, .. } => replica.receive(call, reply, &mut context),
        event => {
            replica.handle(event, &mut context);
            Outcome::Continue
        }
    };
    match outcome {
        Outcome::Continue => {}
        Outcome::Members(teams) => keep_teams(account, &teams, effects),
        Outcome::Revoked if space == Space::Personal => erase_account(client, effects),
        Outcome::Revoked => erase_space(account, &space, effects),
    }
}

/// Answers to a space that is gone are dropped without a word, but the person hears about theirs.
fn refuse_unknown(space: Space, epoch: Option<u64>, effects: &mut Vec<Effect>) {
    if epoch.is_none() {
        effects.push(Effect::Refused {
            space,
            reason: RefusedEvent::NotReadable,
        });
    }
}

fn for_each(
    client: &mut Client,
    env: &Env,
    effects: &mut Vec<Effect>,
    action: impl Fn(&mut Replica, &mut Context),
) {
    let Client {
        account: Some(account),
        next_epoch,
    } = client
    else {
        return;
    };
    for (space, replica) in &mut account.spaces {
        let mut context = Context {
            next_epoch,
            space,
            person: &account.person,
            env,
            effects,
        };
        action(replica, &mut context);
    }
}

fn keep_teams(account: &mut Account, teams: &BTreeSet<TeamId>, effects: &mut Vec<Effect>) {
    let gone: Vec<Space> = account
        .spaces
        .keys()
        .filter(|space| matches!(space, Space::Team(team) if !teams.contains(team)))
        .cloned()
        .collect();
    for space in gone {
        erase_space(account, &space, effects);
    }
}

fn erase_space(account: &mut Account, space: &Space, effects: &mut Vec<Effect>) {
    if let Some(replica) = account.spaces.remove(space) {
        hide_answer(space, &replica, effects);
        effects.push(Effect::Erase {
            target: EraseTarget::Space(space.clone()),
            lost_edits: replica.unsent.edits(),
        });
    }
}

pub(crate) fn take_epoch(next_epoch: &mut u64) -> u64 {
    *next_epoch += 1;
    *next_epoch - 1
}

impl Replica {
    fn handle(&mut self, event: Event, context: &mut Context) {
        let result = match event {
            Event::Sync { .. } => {
                self.sync(context);
                Ok(())
            }
            Event::Unsealed { unsent, .. } => {
                self.unseal(unsent, context);
                Ok(())
            }
            Event::Answered { evidence, .. } => {
                self.take_answer(evidence, context);
                Ok(())
            }
            Event::EvidenceSeen { evidence, .. } => {
                self.see_evidence(&evidence, context);
                Ok(())
            }
            Event::EditDraft { shown, text, .. } => {
                self.change_unsent(context, |rows, unsent, env| {
                    unsent.edit_draft(&rows.draft, shown, text, env.id.clone());
                    Ok(())
                })
            }
            Event::ResolveDraft {
                question,
                head,
                resolution,
                ..
            } => self.change_unsent(context, |_, unsent, env| {
                match unsent.resolve_draft(&question, &head, resolution, env.id.clone()) {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(RefusedEvent::NoConflict),
                    Err(error) => Err(RefusedEvent::Merge(error)),
                }
            }),
            Event::DiscardDraft { .. } => self.change_unsent(context, |_, unsent, _| {
                unsent.discard_draft();
                Ok(())
            }),
            Event::MergeSeen { last, .. } => self.change_unsent(context, |_, unsent, _| {
                unsent.forget_merges(&last);
                Ok(())
            }),
            Event::QueueGoal {
                title,
                query,
                events,
                replaces,
                ..
            } => {
                let new = NewGoal {
                    title,
                    query,
                    events,
                    replaces,
                };
                let space = context.space;
                self.change_unsent(context, |rows, unsent, env| {
                    outbox::queue(&mut unsent.goals, new, env.id.clone(), space, rows)
                })
            }
            Event::DiscardGoal { id, .. } => self.change_unsent(context, |_, unsent, _| {
                outbox::discard(&mut unsent.goals, &id)
            }),
            Event::SignedIn { .. }
            | Event::SignedOut
            | Event::Tick
            | Event::ConnectionLost
            | Event::Reply { .. } => Ok(()),
        };
        if let Err(reason) = result {
            context.refuse(reason);
        }
    }
}
