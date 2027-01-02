//! What holds for every order of events. The single cases are in `apps/orbit/tests/vectors`.
//!
//! A person types, another person changes the same draft on a small server, and the network loses,
//! repeats and delays messages. Every piece of text has its own number, so none can vanish unseen.

use orbit_client::{
    Client, DraftEdit, Effect, Env, EraseTarget, Event, Failure, Held, MergeState, RefusedEvent,
    Replica, Reply, Saved, SavedSpace, StoredPart, reduce,
};
use orbit_rules::merge::{Merge, Segment, merge, resolve};
use orbit_types::{
    Action, Collection, Command, DeltaPage, DraftHead, ErrorCode, Feature, IndexPage, Pick,
    RequestId, Resolution, Revision, Row, SaveDraft, Space, Submitted, TeamId,
};
use proptest::{
    collection::vec,
    prelude::*,
    sample::{Index, select},
    test_runner::TestCaseError,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const START: &str = "장소 본관\n시간 세 시\n준비물 노트북\n참석자 다섯 명";

/// One change of a text. The number that it writes is new every time.
#[derive(Debug, Clone)]
enum Typing {
    Append(Index),
    Insert(Index),
    Delete(Index),
}

#[derive(Debug, Clone)]
enum Do {
    Sync,
    /// One of two editors shows what the client has now.
    Look(bool),
    /// The person changes the text in one of the editors, which can be an old one.
    Type(bool, Typing),
    Resolve(Vec<Option<bool>>),
    Discard,
    SeeMerges,
    OtherTypes(Typing),
    /// The other person removes the line with the newest number.
    OtherRemoves,
    Queue,
    Correct(Index),
    DiscardGoal(Index),
    /// The open request reaches the server, and the answer arrives.
    Answer,
    /// The first value says whether the request still reaches the server.
    Lose(bool),
    Refuse(ErrorCode),
    /// An answer that no open request waits for.
    Replay(Index),
    Ask,
    AskArrives,
    Poll,
    NewEvidence,
    Period(u32),
    Goals(bool),
    Team(bool),
    /// Whether the rows come in two pages.
    Split(bool),
    Disconnect,
    Restart,
    SignOut,
}

fn typing() -> impl Strategy<Value = Typing> {
    prop_oneof![
        3 => any::<Index>().prop_map(Typing::Append),
        1 => any::<Index>().prop_map(Typing::Insert),
        1 => any::<Index>().prop_map(Typing::Delete),
    ]
}

fn step() -> impl Strategy<Value = Do> {
    let codes = vec![
        ErrorCode::Invalid,
        ErrorCode::Denied,
        ErrorCode::Conflict,
        ErrorCode::Unavailable,
        ErrorCode::RateLimited,
        ErrorCode::SignInRequired,
    ];
    prop_oneof![
        8 => Just(Do::Sync),
        4 => any::<bool>().prop_map(Do::Look),
        8 => (any::<bool>(), typing()).prop_map(|(editor, change)| Do::Type(editor, change)),
        4 => vec(any::<Option<bool>>(), 0..6).prop_map(Do::Resolve),
        1 => Just(Do::Discard),
        1 => Just(Do::SeeMerges),
        4 => typing().prop_map(Do::OtherTypes),
        2 => Just(Do::OtherRemoves),
        2 => Just(Do::Queue),
        2 => any::<Index>().prop_map(Do::Correct),
        1 => any::<Index>().prop_map(Do::DiscardGoal),
        24 => Just(Do::Answer),
        3 => any::<bool>().prop_map(Do::Lose),
        1 => select(codes).prop_map(Do::Refuse),
        2 => any::<Index>().prop_map(Do::Replay),
        2 => Just(Do::Ask),
        2 => Just(Do::AskArrives),
        1 => Just(Do::Poll),
        1 => Just(Do::NewEvidence),
        1 => select(vec![0, 5, 60]).prop_map(Do::Period),
        1 => prop::bool::weighted(0.8).prop_map(Do::Goals),
        1 => prop::bool::weighted(0.8).prop_map(Do::Team),
        1 => any::<bool>().prop_map(Do::Split),
        1 => Just(Do::Disconnect),
        1 => Just(Do::Restart),
        1 => prop::bool::weighted(0.1).prop_map(|out| if out { Do::SignOut } else { Do::Sync }),
    ]
}

fn read<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn id(number: usize) -> RequestId {
    read(json!(format!("{number:032}")))
}

fn revision(text: &str) -> Revision {
    read(json!(text))
}

type Numbers = BTreeSet<usize>;
type Rights = (BTreeSet<TeamId>, BTreeSet<Feature>);

/// The numbers in `text`, which are written as `[12]`.
fn numbers(text: &str) -> Numbers {
    text.split('[')
        .filter_map(|part| part.split_once(']')?.0.parse().ok())
        .collect()
}

fn typed(text: &str, change: &Typing, number: usize) -> String {
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    match change {
        Typing::Append(at) => {
            let line = at.index(lines.len());
            lines[line].push_str(&format!(" [{number}]"));
        }
        Typing::Insert(at) => {
            lines.insert(
                at.index(lines.len() + 1),
                format!("새로 적은 줄 [{number}]"),
            );
        }
        Typing::Delete(at) if lines.len() > 1 => {
            lines.remove(at.index(lines.len()));
        }
        Typing::Delete(_) => {}
    }
    lines.join("\n")
}

/// What the server does with one space, as far as the client can see.
struct Server {
    history: Vec<DraftHead>,
    /// What it answers when a save is repeated.
    saves: BTreeMap<RequestId, DraftHead>,
    /// Otherwise a repeated save is a conflict.
    remembers_saves: bool,
    accepted: BTreeSet<RequestId>,
    /// Accepted goals: the title is the number of the goal that the person had in mind.
    goals: BTreeMap<RequestId, String>,
    evidence: usize,
    period: u32,
    has_goals: bool,
    has_team: bool,
    is_split: bool,
}

impl Server {
    fn head(&self) -> &DraftHead {
        self.history.last().unwrap()
    }

    fn push(&mut self, text: String) -> DraftHead {
        let revision = revision(&format!("d{}", self.history.len()));
        self.history.push(DraftHead { revision, text });
        self.head().clone()
    }

    fn answer(&mut self, command: &Command) -> Reply {
        match &command.action {
            Action::Delta { cursor } => {
                let is_second = cursor
                    .as_ref()
                    .is_some_and(|cursor| cursor.as_str() == "half");
                Reply::Delta(Box::new(self.page(is_second)))
            }
            Action::IndexDelta { .. } => Reply::IndexDelta(Box::new(read::<IndexPage>(json!({
                "cursor": "i", "reset": true, "upserts": [
                    {"id": "a", "source": "s", "title": "비밀", "text": "", "updated": 0, "vector": []}
                ],
            })))),
            Action::SaveDraft(save) => self.save(save),
            Action::SubmitGoal(goal) => {
                let id = goal.request_id.clone();
                self.goals.insert(id.clone(), goal.title.clone());
                Reply::Submitted(Submitted { id })
            }
        }
    }

    fn page(&self, is_second: bool) -> DeltaPage {
        let more = self.is_split && !is_second;
        let mut features = vec!["ask", "graph", "index", "read", "resolve"];
        features.extend(self.has_goals.then_some("goals"));
        read(json!({
            "cursor": if more { "half" } else { "c" }, "reset": !is_second, "more": more,
            "person": "p1",
            "teams": if self.has_team { vec!["t1"] } else { vec![] },
            "features": features,
            "limits": {"events": 21, "budget": 24, "offline_seconds": self.period},
            "evidence": format!("e{}", self.evidence), "draft": self.head(),
            "upserts": [
                {"key": "a", "collection": "agenda", "value": "비밀"},
                {"key": "g", "collection": "goals", "value": "비밀"},
            ],
        }))
    }

    fn save(&mut self, save: &SaveDraft) -> Reply {
        if let Some(head) = self.saves.get(&save.request_id) {
            return Reply::Saved(head.clone());
        }
        let refused = |code| Reply::Failed(Failure::Refused(code));
        let head = self.head().clone();
        if save.expected != head.revision {
            return refused(ErrorCode::Conflict);
        }
        let base = self.history.iter().find(|old| old.revision == save.base);
        let merged = merge(&base.unwrap().text, &save.text, &head.text).unwrap();
        let text = match (&save.resolution, merged) {
            (None, Merge::Merged(merged)) => merged.text,
            (None, Merge::Conflicted(_)) => return refused(ErrorCode::Conflict),
            (Some(resolution), merged) => {
                let conflict = match &merged {
                    Merge::Conflicted(conflict) => Some(conflict),
                    Merge::Merged(_) => None,
                };
                let result = resolve(conflict, &save.text, &head.text, resolution);
                result.expect("the server can repeat the choice").text
            }
        };
        let head = self.push(text);
        if self.remembers_saves {
            self.saves.insert(save.request_id.clone(), head.clone());
        }
        self.accepted.insert(save.request_id.clone());
        Reply::Saved(head)
    }
}

/// Everything around the client.
struct World {
    client: Client,
    now: i64,
    step: usize,
    space: Space,
    server: Server,
    /// What the platform stored.
    disk: BTreeMap<Space, SavedSpace>,
    /// Whether an answer is on the screen.
    answer_on_screen: bool,
    asked: Option<(u64, Revision, Rights)>,
    /// What the person was allowed to do when they asked for the answer on the screen.
    rights: Rights,
    open: Option<(u64, u64, Command)>,
    earlier: Vec<Event>,
    editors: [Option<DraftHead>; 2],
    /// Written numbers that nobody removed on purpose.
    alive: Numbers,
    /// Numbers that the other person removed and nobody brought back on purpose.
    removed_by_other: Numbers,
    /// Numbers in an edit that the server did not have when the other person removed them. The
    /// person has to hear about that.
    unheard: Numbers,
    /// The goal that a request id stands for, and whether the server definitely refused it.
    goal_ids: BTreeMap<RequestId, (String, bool)>,
}

impl World {
    fn new(space: Space, remembers_saves: bool) -> Self {
        let mut server = Server {
            history: Vec::new(),
            saves: BTreeMap::new(),
            remembers_saves,
            accepted: BTreeSet::new(),
            goals: BTreeMap::new(),
            evidence: 0,
            period: 60,
            has_goals: true,
            has_team: true,
            is_split: false,
        };
        server.push(START.to_owned());
        Self {
            client: Client::default(),
            now: 100_000,
            step: 0,
            space,
            server,
            disk: BTreeMap::new(),
            answer_on_screen: false,
            asked: None,
            rights: Rights::default(),
            open: None,
            earlier: Vec::new(),
            editors: [None, None],
            alive: Numbers::new(),
            removed_by_other: Numbers::new(),
            unheard: Numbers::new(),
            goal_ids: BTreeMap::new(),
        }
    }

    fn replica(&self) -> Option<&Replica> {
        self.client.replica(&self.space)
    }

    fn epoch(&self) -> u64 {
        self.replica().map_or(0, |replica| replica.epoch)
    }

    fn draft(&self) -> Option<&DraftEdit> {
        match &self.replica()?.unsent {
            Held::Open(unsent) => unsent.draft.as_ref(),
            Held::Sealed { .. } => None,
        }
    }

    /// The numbers that somebody can still find: on the server, on the device or in the list.
    fn found(&self) -> Numbers {
        let mut found = numbers(&self.server.head().text);
        let on_disk = self.disk.get(&self.space).map(|saved| &saved.unsent);
        let in_memory = self.replica().map(|replica| &replica.unsent);
        for held in on_disk.into_iter().chain(in_memory) {
            if let Held::Open(unsent) = held {
                found.extend(numbers(&serde_json::to_string(unsent).unwrap()));
            }
        }
        found
    }

    fn send(&mut self, event: Event) -> Result<Vec<Effect>, TestCaseError> {
        self.step += 1;
        let env = Env {
            now: self.now,
            id: id(self.step),
        };
        let (client, effects) = reduce(std::mem::take(&mut self.client), event, &env);
        self.client = client;
        for effect in &effects {
            self.carry_out(effect)?;
        }
        let has_edit = |draft: &DraftEdit| {
            draft.text != draft.base.text || draft.merge != MergeState::NotNeeded
        };
        if !self.draft().is_some_and(has_edit) {
            // The person took the whole edit back. What others change now is no merge.
            let rows = self.replica().and_then(|replica| replica.rows.as_ref());
            let known = rows.map(|rows| numbers(&rows.draft.text));
            self.unheard
                .retain(|number| !known.as_ref().is_some_and(|known| known.contains(number)));
        }
        self.check(&effects)?;
        // The platform reads the sealed edits at once.
        for effect in &effects {
            if let Effect::Unseal { space, epoch } = effect {
                let Held::Open(unsent) = self.disk[space].unsent.clone() else {
                    unreachable!("the disk keeps the edits readable for the test");
                };
                self.send(Event::Unsealed {
                    space: space.clone(),
                    epoch: *epoch,
                    unsent,
                })?;
            }
        }
        Ok(effects)
    }

    fn carry_out(&mut self, effect: &Effect) -> Result<(), TestCaseError> {
        match effect {
            Effect::Send {
                epoch,
                call,
                command,
            } => {
                prop_assert!(self.open.is_none(), "two requests at once");
                prop_assert_eq!(*epoch, self.epoch());
                if let Action::SubmitGoal(goal) = &command.action {
                    let Held::Open(unsent) = &self.disk[&self.space].unsent else {
                        unreachable!()
                    };
                    let stored = unsent.goals.iter().find(|item| item.goal == *goal);
                    prop_assert!(stored.is_some_and(|item| item.is_sent), "not stored first");
                    let other = self.goal_ids.iter().find(|(id, (title, is_refused))| {
                        **id != goal.request_id && *title == goal.title && !is_refused
                    });
                    prop_assert!(other.is_none(), "a second id for an open goal: {other:?}");
                    let entry = (goal.title.clone(), false);
                    self.goal_ids.insert(goal.request_id.clone(), entry);
                }
                self.open = Some((*epoch, *call, command.clone()));
            }
            Effect::Store { space, part } => {
                let saved = self.disk.entry(space.clone()).or_default();
                match part {
                    StoredPart::Rows(rows) => {
                        prop_assert!(rows.period() > 0, "rows are stored without a period");
                        saved.rows = Some((**rows).clone());
                    }
                    StoredPart::Index(index) => saved.index = Some((**index).clone()),
                    StoredPart::Unsent { edits, unsent } => {
                        prop_assert_eq!(*edits, unsent.edits());
                        saved.unsent = Held::Open(unsent.clone());
                    }
                }
            }
            Effect::Erase { target, lost_edits } => {
                // The person is told how many edits are gone. The list was a notice already.
                let erased: Vec<Space> = match target {
                    EraseTarget::Account => self.disk.keys().cloned().collect(),
                    EraseTarget::Space(space) | EraseTarget::Unsent(space) => vec![space.clone()],
                    EraseTarget::Rows(space) => {
                        self.disk.entry(space.clone()).or_default().rows = None;
                        vec![]
                    }
                    EraseTarget::Index(space) => {
                        self.disk.entry(space.clone()).or_default().index = None;
                        vec![]
                    }
                };
                if matches!(target, EraseTarget::Account | EraseTarget::Space(_)) {
                    self.open = None;
                }
                for space in erased {
                    let saved = self.disk.entry(space).or_default();
                    let unsent = std::mem::take(&mut saved.unsent);
                    if !matches!(target, EraseTarget::Unsent(_)) {
                        *saved = SavedSpace::default();
                    }
                    if let Held::Open(unsent) = unsent {
                        let mut told = numbers(&serde_json::to_string(&unsent.merges).unwrap());
                        if *lost_edits > 0 {
                            told.extend(numbers(&serde_json::to_string(&unsent).unwrap()));
                        }
                        self.forget(|number| told.contains(number));
                    }
                }
            }
            Effect::ShowAnswer { .. } => self.answer_on_screen = true,
            Effect::HideAnswers { .. } => self.answer_on_screen = false,
            // The client gave up on the open request.
            Effect::SyncEnded { .. } => self.open = None,
            _ => {}
        }
        Ok(())
    }

    fn check(&self, effects: &[Effect]) -> Result<(), TestCaseError> {
        let found = self.found();
        let gone: Vec<_> = self.alive.difference(&found).collect();
        prop_assert!(gone.is_empty(), "text vanished: {gone:?} {effects:?}");
        let unheard: Vec<_> = self.unheard.difference(&found).collect();
        prop_assert!(unheard.is_empty(), "nobody was told about {unheard:?}");

        let replica = self.replica();
        let readable = replica.and_then(|replica| replica.readable(self.now));
        if self.answer_on_screen {
            let answer = replica.and_then(|replica| replica.answer.as_ref());
            let rows = readable.expect("an answer is on the screen without rows");
            prop_assert!(answer.is_some_and(|a| a.is_shown && a.evidence == rows.evidence));
            let (teams, features) = &self.rights;
            prop_assert!(rows.teams.is_superset(teams) && rows.features.is_superset(features));
        }
        let Some(replica) = replica else {
            return Ok(());
        };
        let waits = replica.round.as_ref().is_none_or(|r| r.open.is_some());
        prop_assert!(waits, "a round waits for nothing: {replica:?}");
        if let Some(rows) = readable {
            let goals = rows.features.contains(&Feature::Goals);
            let is_goal = |row: &Row| row.collection == Collection::Goals;
            prop_assert!(goals || !rows.rows.values().any(is_goal));
        } else {
            prop_assert!(replica.rows.is_none());
            prop_assert!(replica.index.is_none() && replica.answer.is_none());
            prop_assert!(replica.draft(self.now).is_none());
            prop_assert!(replica.search("비밀", self.now).is_none());
            let is_open =
                matches!(&replica.unsent, Held::Open(unsent) if **unsent != Default::default());
            prop_assert!(replica.online || !is_open, "edits are open without rows");
        }
        let text = serde_json::to_string(&self.client).unwrap();
        prop_assert_eq!(
            &serde_json::from_str::<Client>(&text).unwrap(),
            &self.client
        );
        Ok(())
    }

    fn forget(&mut self, is_known: impl Fn(&usize) -> bool) {
        self.alive.retain(|number| !is_known(number));
        self.unheard.retain(|number| !is_known(number));
    }

    /// The person or the other person knowingly replaced `before` with `after`.
    fn replaced(&mut self, before: &str, after: &str) -> Numbers {
        let after = numbers(after);
        let gone: Numbers = numbers(before).difference(&after).copied().collect();
        self.forget(|number| gone.contains(number));
        gone
    }

    fn reply(&mut self, reply: Reply) -> Result<(), TestCaseError> {
        let Some((epoch, call, command)) = self.open.take() else {
            return Ok(());
        };
        if let (Reply::Failed(Failure::Refused(code)), Action::SubmitGoal(goal)) =
            (&reply, &command.action)
        {
            let is_definite = matches!(
                code,
                ErrorCode::Invalid | ErrorCode::Denied | ErrorCode::Conflict
            );
            self.goal_ids.get_mut(&goal.request_id).unwrap().1 |= is_definite;
        }
        let was_open = self.replica().and_then(|replica| replica.round.as_ref());
        let was_open = was_open.is_some_and(|round| round.open.is_some());
        let failed_without_period = self.replica().is_some_and(|replica| {
            let rows = replica.rows.as_ref();
            let staged = replica.staged_rows.as_ref();
            rows.is_some_and(|rows| rows.period() == 0)
                || staged.is_some_and(|staged| staged.offline_seconds == 0)
        }) && matches!(
            reply,
            Reply::Failed(
                Failure::Lost
                    | Failure::Unreadable
                    | Failure::Refused(
                        ErrorCode::Unavailable | ErrorCode::RateLimited | ErrorCode::SignInRequired
                    )
            )
        );
        let event = Event::Reply {
            space: command.space,
            epoch,
            call,
            reply,
        };
        self.earlier.push(event.clone());
        self.send(event)?;
        if was_open && failed_without_period {
            let text = serde_json::to_string(&self.client).unwrap();
            prop_assert!(!text.contains("비밀"), "downloaded data stays: {text}");
        }
        Ok(())
    }

    fn act(&mut self, action: Do) -> Result<(), TestCaseError> {
        let space = self.space.clone();
        match action {
            Do::Sync => {
                let space = Some(space);
                self.send(Event::Sync { space })?;
            }
            Do::Look(editor) => {
                self.editors[usize::from(editor)] =
                    self.replica().and_then(|replica| replica.draft(self.now));
            }
            Do::Type(editor, change) => self.type_text(usize::from(editor), &change)?,
            Do::Resolve(picks) => self.resolve(&picks)?,
            Do::Discard => {
                let text = self.draft().map(|draft| {
                    let sent = draft.sent.as_ref().map(|sent| sent.result.clone());
                    format!("{}{}{sent:?}", draft.text, draft.content())
                });
                let listed = self.found_in_list();
                let head = numbers(&self.server.head().text);
                let gone = numbers(&text.unwrap_or_default());
                self.forget(|number| {
                    gone.contains(number) && !listed.contains(number) && !head.contains(number)
                });
                self.editors = [None, None];
                self.send(Event::DiscardDraft { space })?;
            }
            Do::SeeMerges => {
                let listed = self.found_in_list();
                let Some(Held::Open(unsent)) = self.replica().map(|r| &r.unsent) else {
                    return Ok(());
                };
                let Some(last) = unsent.merges.last().map(|merge| merge.id.clone()) else {
                    return Ok(());
                };
                let rest = match self.draft() {
                    Some(draft) => numbers(&format!("{}{}", draft.text, draft.content())),
                    None => {
                        let mut rest = numbers(&self.server.head().text);
                        // A save that was discarded too late can still become the head.
                        let open = self.open.as_ref().map(|(_, _, command)| &command.action);
                        if let Some(Action::SaveDraft(save)) = open {
                            let saved = numbers(&serde_json::to_string(save).unwrap());
                            rest.retain(|number| saved.contains(number));
                        }
                        rest
                    }
                };
                let is_seen = |number: &usize| listed.contains(number) && !rest.contains(number);
                self.forget(is_seen);
                self.send(Event::MergeSeen { space, last })?;
            }
            Do::OtherTypes(change) => {
                let text = typed(&self.server.head().text, &change, self.step + 1_000);
                self.other_saves(text);
            }
            Do::OtherRemoves => {
                let text = self.server.head().text.clone();
                let newest = numbers(&text).last().map(|number| format!("[{number}]"));
                let is_kept = |line: &&str| newest.as_ref().is_some_and(|n| !line.contains(n));
                let rest: Vec<_> = text.split('\n').filter(is_kept).collect();
                if !rest.is_empty() {
                    self.other_saves(rest.join("\n"));
                }
            }
            Do::Queue => {
                let title = format!("목표 {}", self.step);
                self.queue(title, None)?;
            }
            Do::Correct(at) => {
                if let Some((id, title)) = self.goal(at) {
                    self.queue(title, Some(id))?;
                }
            }
            Do::DiscardGoal(at) => {
                if let Some((id, _)) = self.goal(at) {
                    self.send(Event::DiscardGoal { space, id })?;
                }
            }
            Do::Answer => {
                if let Some((_, _, command)) = self.open.clone() {
                    let reply = self.answer(&command)?;
                    self.reply(reply)?;
                }
            }
            Do::Lose(arrives) => {
                if let Some((_, _, command)) = self.open.clone() {
                    if arrives {
                        self.answer(&command)?;
                    }
                    self.reply(Reply::Failed(Failure::Lost))?;
                }
            }
            Do::Refuse(code) => {
                // The server looks for the request id before it refuses anything.
                let is_known = self.open.as_ref().is_some_and(|(_, _, c)| match &c.action {
                    Action::SaveDraft(save) => self.server.saves.contains_key(&save.request_id),
                    Action::SubmitGoal(goal) => self.server.goals.contains_key(&goal.request_id),
                    _ => false,
                });
                if !is_known {
                    self.reply(Reply::Failed(Failure::Refused(code)))?;
                }
            }
            Do::Replay(at) => {
                if !self.earlier.is_empty() {
                    let event = self.earlier[at.index(self.earlier.len())].clone();
                    self.send(Event::Tick)?;
                    let before = self.client.clone();
                    let effects = self.send(event)?;
                    prop_assert!(effects.is_empty(), "{effects:?}");
                    prop_assert_eq!(&before, &self.client);
                }
            }
            Do::Ask => {
                let evidence = revision(&format!("e{}", self.server.evidence));
                let rows = self.replica().and_then(|replica| replica.rows.as_ref());
                let rights = rows.map(|rows| (rows.teams.clone(), rows.features.clone()));
                self.asked = Some((self.epoch(), evidence, rights.unwrap_or_default()));
            }
            Do::AskArrives => {
                if let Some((epoch, evidence, rights)) = self.asked.take() {
                    self.rights = rights;
                    self.send(Event::Answered {
                        space,
                        epoch,
                        evidence,
                    })?;
                }
            }
            Do::Poll => {
                let evidence = revision(&format!("e{}", self.server.evidence));
                let epoch = self.epoch();
                self.send(Event::EvidenceSeen {
                    space,
                    epoch,
                    evidence,
                })?;
            }
            Do::NewEvidence => self.server.evidence += 1,
            Do::Period(seconds) => self.server.period = seconds,
            Do::Goals(has_goals) => self.server.has_goals = has_goals,
            Do::Team(has_team) => self.server.has_team = has_team,
            Do::Split(is_split) => self.server.is_split = is_split,
            Do::Disconnect => {
                self.open = None;
                self.send(Event::ConnectionLost)?;
                // The platform also gives up on the open request.
                let round = self.replica().and_then(|replica| replica.round.as_ref());
                if let Some(call) = round.and_then(|round| round.open.as_ref()).map(|c| c.id) {
                    let epoch = self.epoch();
                    self.send(Event::Reply {
                        space,
                        epoch,
                        call,
                        reply: Reply::Failed(Failure::Lost),
                    })?;
                }
            }
            Do::Restart => {
                self.client = Client::default();
                self.open = None;
                self.earlier.clear();
                self.asked = None;
                self.answer_on_screen = false;
                self.editors = [None, None];
                self.sign_in()?;
            }
            Do::SignOut => {
                self.send(Event::SignedOut)?;
                prop_assert!(self.client.account.is_none());
                self.sign_in()?;
            }
        }
        Ok(())
    }

    fn other_saves(&mut self, text: String) {
        let before = self.server.head().text.clone();
        let removed = self.replaced(&before, &text);
        if let Some(draft) = self.draft() {
            let sent = draft.sent.as_ref().map(|sent| &sent.save.request_id);
            let is_edit = draft.text != draft.onto.text;
            if is_edit && !sent.is_some_and(|id| self.server.accepted.contains(id)) {
                let edited = numbers(&draft.text);
                self.unheard.extend(removed.intersection(&edited));
            }
        }
        self.removed_by_other.extend(removed);
        self.alive
            .extend(numbers(&text).difference(&numbers(&before)));
        self.server.push(text);
        self.step += 1;
    }

    fn sign_in(&mut self) -> Result<(), TestCaseError> {
        let person = read(json!("p1"));
        let spaces = self.disk.clone();
        let saved = Some(Saved { person, spaces });
        let person = read(json!("p1"));
        self.send(Event::SignedIn { person, saved })?;
        Ok(())
    }

    /// The server works on a command. What it saves is what the editor showed.
    fn answer(&mut self, command: &Command) -> Result<Reply, TestCaseError> {
        let before = self.server.head().text.clone();
        let accepted = self.server.goals.clone();
        let reply = self.server.answer(command);
        let (before, after) = (numbers(&before), numbers(&self.server.head().text));
        let is_back =
            |number: &&usize| !before.contains(number) && self.removed_by_other.contains(number);
        let returned: Vec<_> = after.iter().filter(is_back).collect();
        prop_assert!(returned.is_empty(), "came back unasked: {returned:?}");
        if let (Reply::Saved(head), Action::SaveDraft(save)) = (&reply, &command.action) {
            let sent = self.draft().and_then(|draft| draft.sent.as_ref());
            if let Some(sent) = sent.filter(|sent| sent.save == *save) {
                prop_assert_eq!(&head.text, &sent.result);
            }
        }
        if let Action::SubmitGoal(goal) = &command.action {
            let twice = accepted
                .iter()
                .find(|(id, title)| **id != goal.request_id && **title == goal.title);
            prop_assert!(twice.is_none(), "the goal runs twice: {twice:?}");
        }
        Ok(reply)
    }

    fn type_text(&mut self, editor: usize, change: &Typing) -> Result<(), TestCaseError> {
        let Some(shown) = self.editors[editor].clone() else {
            return Ok(());
        };
        let text = typed(&shown.text, change, self.step + 1_000);
        let before = self.alive.clone();
        let new: Numbers = numbers(&text)
            .difference(&numbers(&shown.text))
            .copied()
            .collect();
        self.replaced(&shown.text, &text);
        let is_taken_back = |draft: &DraftEdit| {
            let is_merge_sent = draft.sent.is_some() && draft.merge != MergeState::NotNeeded;
            draft.base.text == text && !is_merge_sent
        };
        if self.draft().is_some_and(is_taken_back) {
            // Nothing of the person is left that a merge could touch.
            self.unheard.clear();
        }
        let effects = self.send(Event::EditDraft {
            space: self.space.clone(),
            shown: shown.clone(),
            text: text.clone(),
        })?;
        if matches!(effects.last(), Some(Effect::Refused { .. })) {
            self.alive = before.intersection(&self.found()).copied().collect();
            self.editors[editor] = None;
        } else {
            self.alive.extend(new);
            self.check(&effects)?;
            let revision = shown.revision;
            self.editors[editor] = Some(DraftHead { revision, text });
        }
        Ok(())
    }

    fn resolve(&mut self, picks: &[Option<bool>]) -> Result<(), TestCaseError> {
        let Some(draft) = self.draft().cloned() else {
            return Ok(());
        };
        let MergeState::Conflicted(conflict) = &draft.merge else {
            return Ok(());
        };
        let choices = conflict.segments.iter();
        let choices = choices
            .filter(|s| matches!(s, Segment::Choice { .. }))
            .count();
        let pick = |at: usize| match picks.get(at).copied().flatten() {
            Some(true) => Pick::Theirs,
            _ => Pick::Mine,
        };
        let resolution = match picks {
            [Some(true)] => Resolution::Theirs,
            [Some(false)] => Resolution::Mine,
            _ => Resolution::Picks((0..choices).map(pick).collect()),
        };
        let effects = self.send(Event::ResolveDraft {
            space: self.space.clone(),
            head: draft.onto.revision.clone(),
            resolution,
        })?;
        match effects.last() {
            Some(Effect::Refused {
                reason: RefusedEvent::NotReadable,
                ..
            }) => return Ok(()),
            Some(Effect::Refused { reason, .. }) => prop_assert!(false, "{reason:?}"),
            _ => {}
        }
        if self.draft().is_none() {
            // The lease ended first.
            return Ok(());
        }
        let content = self.draft().unwrap().content().to_owned();
        self.replaced(&format!("{}{}", draft.text, draft.onto.text), &content);
        let chosen = numbers(&content);
        self.removed_by_other
            .retain(|number| !chosen.contains(number));
        Ok(())
    }

    fn found_in_list(&self) -> Numbers {
        match self.replica().map(|replica| &replica.unsent) {
            Some(Held::Open(unsent)) => numbers(&serde_json::to_string(&unsent.merges).unwrap()),
            _ => Numbers::new(),
        }
    }

    fn goal(&self, at: Index) -> Option<(RequestId, String)> {
        let Held::Open(unsent) = &self.replica()?.unsent else {
            return None;
        };
        let goals = &unsent.goals;
        let goal = &goals.get(at.index(goals.len().max(1)))?.goal;
        Some((goal.request_id.clone(), goal.title.clone()))
    }

    fn queue(&mut self, title: String, replaces: Option<RequestId>) -> Result<(), TestCaseError> {
        self.send(Event::QueueGoal {
            space: self.space.clone(),
            title,
            query: format!("내용 {}", self.step),
            events: Vec::new(),
            replaces,
        })?;
        Ok(())
    }
}

fn cases() -> u32 {
    let cases = std::env::var("PROPTEST_CASES").ok();
    cases.and_then(|cases| cases.parse().ok()).unwrap_or(300)
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: cases(),
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn nothing_is_lost_shown_too_long_or_sent_twice(
        in_team in any::<bool>(),
        remembers_saves in any::<bool>(),
        steps in vec((step(), prop_oneof![9 => 0..50i64, 1 => 0..70_000i64]), 1..120),
    ) {
        let team: TeamId = read(json!("t1"));
        let space = if in_team { Space::Team(team) } else { Space::Personal };
        let mut world = World::new(space, remembers_saves);
        world.sign_in()?;
        for action in [Do::Sync, Do::Answer, Do::Answer, Do::Look(false)] {
            world.act(action)?;
        }
        for (action, pause) in steps {
            world.now += pause;
            world.act(action)?;
        }
    }
}
