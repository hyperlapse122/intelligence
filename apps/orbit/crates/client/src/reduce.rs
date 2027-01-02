use crate::{
    message::*,
    outbox::NewGoal,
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
        spaces: [(Space::Personal, Replica::new(take_epoch(client)))].into(),
    };
    match saved {
        Some(saved) if saved.person == account.person => {
            for (space, saved) in saved.spaces {
                let restored = Replica {
                    rows: saved.rows,
                    index: saved.index,
                    unsent: saved.unsent,
                    ..Replica::new(take_epoch(client))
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
        effects.push(Effect::Erase {
            target: EraseTarget::Account,
            lost_edits: account.spaces.values().map(|r| r.unsent.edits()).sum(),
        });
    }
}

fn expire(client: &mut Client, env: &Env, effects: &mut Vec<Effect>) {
    let Some(account) = &mut client.account else {
        return;
    };
    for (space, replica) in &mut account.spaces {
        let mut context = Context {
            space,
            person: &account.person,
            env,
            effects,
        };
        if replica.expire(&mut context) {
            replica.epoch = client.next_epoch;
            client.next_epoch += 1;
        }
    }
}

fn route(client: &mut Client, event: Event, env: &Env, effects: &mut Vec<Effect>) {
    let (space, epoch) = match &event {
        Event::SignedIn { .. } | Event::SignedOut | Event::Tick => return,
        Event::ConnectionLost => return for_each(client, env, effects, Replica::go_offline),
        Event::Sync { space: None } => return for_each(client, env, effects, Replica::sync),
        Event::Sync { space: Some(space) } => (space.clone(), None),
        Event::Reply { space, epoch, .. }
        | Event::Unsealed { space, epoch, .. }
        | Event::Answered { space, epoch, .. }
        | Event::EvidenceSeen { space, epoch, .. } => (space.clone(), Some(*epoch)),
        Event::EditDraft { space, .. }
        | Event::ResolveDraft { space, .. }
        | Event::DiscardDraft { space }
        | Event::MergeSeen { space }
        | Event::QueueGoal { space, .. }
        | Event::DiscardGoal { space, .. } => (space.clone(), None),
    };
    let is_sync = matches!(event, Event::Sync { .. });
    let new_epoch = client.next_epoch;
    let Some(account) = &mut client.account else {
        return;
    };
    if is_sync && !account.spaces.contains_key(&space) {
        client.next_epoch += 1;
        account
            .spaces
            .insert(space.clone(), Replica::new(new_epoch));
    }
    let mut context = Context {
        space: &space,
        person: &account.person,
        env,
        effects,
    };
    let Some(replica) = account.spaces.get_mut(&space) else {
        // Answers to a space that is gone are dropped without a word.
        if epoch.is_none() {
            context.refuse(RefusedEvent::NotReadable);
        }
        return;
    };
    if epoch.is_some_and(|epoch| epoch != replica.epoch) {
        return;
    }
    let outcome = match event {
        Event::Reply { reply, .. } => replica.receive(reply, &mut context),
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

fn for_each(
    client: &mut Client,
    env: &Env,
    effects: &mut Vec<Effect>,
    action: impl Fn(&mut Replica, &mut Context),
) {
    let Some(account) = &mut client.account else {
        return;
    };
    for (space, replica) in &mut account.spaces {
        let mut context = Context {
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
        effects.push(Effect::Erase {
            target: EraseTarget::Space(space.clone()),
            lost_edits: replica.unsent.edits(),
        });
    }
}

fn take_epoch(client: &mut Client) -> u64 {
    client.next_epoch += 1;
    client.next_epoch - 1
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
                self.show_answer(evidence, context);
                Ok(())
            }
            Event::EvidenceSeen { evidence, .. } => {
                self.see_evidence(&evidence, context);
                Ok(())
            }
            Event::EditDraft { text, .. } => self.edit_draft(text, context),
            Event::ResolveDraft {
                head, resolution, ..
            } => self.resolve_draft(&head, resolution, context),
            Event::DiscardDraft { .. } => self.change_unsent(context, |_, unsent, _| {
                unsent.draft = None;
                Ok(())
            }),
            Event::MergeSeen { .. } => {
                self.forget_merge(context);
                Ok(())
            }
            Event::QueueGoal {
                title,
                query,
                events,
                replaces,
                ..
            } => self.queue_goal(
                NewGoal {
                    title,
                    query,
                    events,
                    replaces,
                },
                context,
            ),
            Event::DiscardGoal { id, .. } => self.discard_goal(&id, context),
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
