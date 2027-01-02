//! What holds for every order of events. The single cases are in `apps/orbit/tests/vectors`.
//!
//! A person types in two editors, another person changes the same draft on a small server, and the
//! network loses, repeats and delays messages. Every piece of text has its own number, so none can
//! vanish unseen.

use orbit_client::{
    Client, Effect, Env, EraseTarget, Event, Failure, Held, MergeState, RefusedEvent, Replica,
    Reply, Saved, SavedSpace, StoredPart, Unsent, reduce,
};
use orbit_rules::merge::{Conflict, Merge, Segment, merge, resolve};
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
enum Choice {
    /// Theirs for the choices that are `true`.
    Picks(Vec<bool>),
    Mine,
    Theirs,
    /// Another text, made from mine.
    Text(Typing),
}

#[derive(Debug, Clone)]
enum Do {
    Sync,
    /// One of two editors shows what the client has now, also an open question.
    Look(bool),
    /// The person changes the text in one of the editors, which can be an old one.
    Type(bool, Typing),
    /// The person answers the question that one of the editors shows.
    Resolve(bool, Choice),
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
    /// The person searches the offline index.
    Search,
    Poll,
    NewEvidence,
    Period(u32),
    Goals(bool),
    Reads(bool),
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

fn choice() -> impl Strategy<Value = Choice> {
    prop_oneof![
        3 => vec(any::<bool>(), 6).prop_map(Choice::Picks),
        1 => Just(Choice::Mine),
        1 => Just(Choice::Theirs),
        2 => typing().prop_map(Choice::Text),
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
        5 => (any::<bool>(), choice()).prop_map(|(editor, choice)| Do::Resolve(editor, choice)),
        1 => Just(Do::Discard),
        1 => Just(Do::SeeMerges),
        4 => typing().prop_map(Do::OtherTypes),
        2 => Just(Do::OtherRemoves),
        3 => Just(Do::Queue),
        2 => any::<Index>().prop_map(Do::Correct),
        1 => any::<Index>().prop_map(Do::DiscardGoal),
        24 => Just(Do::Answer),
        3 => any::<bool>().prop_map(Do::Lose),
        3 => select(codes).prop_map(Do::Refuse),
        2 => any::<Index>().prop_map(Do::Replay),
        2 => Just(Do::Ask),
        2 => Just(Do::AskArrives),
        1 => Just(Do::Search),
        1 => Just(Do::Poll),
        1 => Just(Do::NewEvidence),
        1 => select(vec![0, 5, 60]).prop_map(Do::Period),
        1 => prop::bool::weighted(0.8).prop_map(Do::Goals),
        1 => prop::bool::weighted(0.8).prop_map(Do::Reads),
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

/// A question as the person sees it.
#[derive(Debug, Clone, PartialEq)]
struct Question {
    id: RequestId,
    head: DraftHead,
    mine: String,
    conflict: Conflict,
}

/// What the device holds of the draft.
#[derive(Debug, Default)]
struct Draft {
    /// What the person wrote and decided, and what came of it, while the server does not have it.
    texts: Vec<String>,
    question: Option<Question>,
    /// The other side of every merge with changes to tell about.
    merged_with: Vec<String>,
    /// The server refused this result as invalid.
    invalid: Option<String>,
    /// A save waits for its answer, or a decision to be sent.
    is_sending: bool,
}

fn look_at(unsent: &Unsent) -> Draft {
    let mut out = Draft::default();
    let merges = unsent.merges.iter().map(|past| past.theirs.clone());
    out.merged_with.extend(merges);
    if let Some(save) = &unsent.outgoing {
        out.is_sending = true;
        out.texts
            .extend([save.change.text.clone(), save.result.text.clone()]);
        if !save.result.notices.is_empty() {
            out.merged_with.push(save.change.onto.text.clone());
        }
        let is_invalid = save.refused == Some(ErrorCode::Invalid);
        out.invalid = is_invalid.then(|| save.result.text.clone());
    }
    if let Some(draft) = &unsent.draft {
        out.texts
            .extend([draft.change.text.clone(), draft.content().to_owned()]);
        match &draft.merge {
            MergeState::Merged(merged) if !merged.notices.is_empty() => {
                out.merged_with.push(draft.change.onto.text.clone());
            }
            MergeState::Conflicted(conflict) => {
                out.question = Some(Question {
                    id: draft.change.request_id.clone(),
                    head: draft.change.onto.clone(),
                    mine: draft.change.text.clone(),
                    conflict: conflict.clone(),
                });
            }
            _ => {}
        }
    }
    out
}

fn answer_to(space: Space, question: &Question, resolution: Resolution) -> Event {
    Event::ResolveDraft {
        space,
        question: question.id.clone(),
        head: question.head.revision.clone(),
        resolution,
    }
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
    /// Every text that came with a save it accepted.
    received: Numbers,
    has_goals: bool,
    can_read: bool,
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
        let mut features = vec!["external"];
        if self.can_read {
            features.extend(["ask", "graph", "index", "read", "resolve"]);
        }
        let has_goals = self.can_read && self.has_goals;
        features.extend(has_goals.then_some("goals"));
        let mut draft = self.head().clone();
        if !has_goals {
            draft.text.clear();
        }
        read(json!({
            "cursor": if more { "half" } else { "c" }, "reset": !is_second, "more": more,
            "person": "p1",
            "teams": if self.has_team { vec!["t1"] } else { vec![] },
            "features": features,
            "limits": {"events": 21, "budget": 24, "offline_seconds": self.period},
            "evidence": format!("e{}", self.evidence), "draft": draft,
            "targets": {"work": "비밀"}, "zone": "Asia/Seoul",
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
        self.received.extend(numbers(&save.text));
        let head = self.push(text);
        if self.remembers_saves {
            self.saves.insert(save.request_id.clone(), head.clone());
        }
        self.accepted.insert(save.request_id.clone());
        Reply::Saved(head)
    }
}

struct LastSave {
    id: RequestId,
    result: String,
    /// The person has another text now. Going back to `result` takes the change back.
    has_changed: bool,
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
    found_on_screen: bool,
    asked: Option<(u64, Revision, Rights)>,
    /// What the person was allowed to do when they asked for the answer on the screen.
    rights: Rights,
    open: Option<(u64, u64, Command)>,
    earlier: Vec<Event>,
    editors: [Option<DraftHead>; 2],
    questions: [Option<Question>; 2],
    /// Written numbers that nobody removed on purpose.
    alive: Numbers,
    /// Numbers in a version that a decision put aside. The server gets that version with the
    /// decision, or the person finds it in the list.
    put_aside: Numbers,
    /// Those of `put_aside` that an answer about the own save put there. That answer is no decision
    /// for the server, so the list alone tells the person about them.
    only_listed: Numbers,
    /// The other side of every merge that the person was not told about yet.
    untold: BTreeSet<String>,
    /// A decision that is not sent yet: the head that it is about and the version of the person.
    decision: Option<(Revision, String)>,
    last_save: Option<LastSave>,
    /// The server refused what the person wrote, and it did not change since.
    is_invalid: bool,
    invalid_goals: BTreeSet<RequestId>,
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
            received: Numbers::new(),
            can_read: true,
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
            found_on_screen: false,
            asked: None,
            rights: Rights::default(),
            open: None,
            earlier: Vec::new(),
            editors: [None, None],
            questions: [None, None],
            alive: Numbers::new(),
            put_aside: Numbers::new(),
            only_listed: Numbers::new(),
            untold: BTreeSet::new(),
            decision: None,
            last_save: None,
            is_invalid: false,
            invalid_goals: BTreeSet::new(),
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

    fn draft(&self) -> Draft {
        match self.replica().map(|replica| &replica.unsent) {
            Some(Held::Open(unsent)) => look_at(unsent),
            _ => Draft::default(),
        }
    }

    /// The numbers that somebody can still find on the device, the list included.
    fn kept(&self) -> Numbers {
        let mut found = Numbers::new();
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
        let is_edit = matches!(event, Event::EditDraft { .. });
        let (client, effects) = reduce(std::mem::take(&mut self.client), event, &env);
        self.client = client;
        for effect in &effects {
            self.carry_out(effect)?;
        }
        if self.draft().texts.is_empty() && is_edit {
            // Nothing of the person is left that a merge could touch.
            self.unheard.clear();
        } else if self.draft().texts.is_empty() {
            // The person took the whole edit back. What others change now is no merge.
            let rows = self.replica().and_then(|replica| replica.rows.as_ref());
            let known = rows.map(|rows| numbers(&rows.draft.text));
            self.unheard
                .retain(|number| !known.as_ref().is_some_and(|known| known.contains(number)));
        }
        self.check(&effects)?;
        self.hear();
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
                if let Action::SaveDraft(save) = &command.action {
                    prop_assert!(!self.is_invalid, "an invalid draft is sent again");
                    let is_known = self
                        .last_save
                        .as_ref()
                        .is_some_and(|last| last.id == save.request_id);
                    if !is_known {
                        let Some(Held::Open(unsent)) = self.replica().map(|r| &r.unsent) else {
                            unreachable!("a save without edits");
                        };
                        let outgoing = unsent.outgoing.as_ref().unwrap();
                        self.last_save = Some(LastSave {
                            id: save.request_id.clone(),
                            result: outgoing.result.text.clone(),
                            has_changed: unsent.draft.is_some(),
                        });
                    }
                }
                if let Action::SubmitGoal(goal) = &command.action {
                    let is_invalid = self.invalid_goals.contains(&goal.request_id);
                    prop_assert!(!is_invalid, "an invalid goal is sent again");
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
                        self.put_aside.retain(|number| !told.contains(number));
                        if *lost_edits > 0 {
                            self.decision = None;
                            self.is_invalid = false;
                        }
                        self.untold.clear();
                    }
                }
            }
            Effect::ShowAnswer { .. } => self.answer_on_screen = true,
            Effect::HideAnswers { .. } => {
                self.answer_on_screen = false;
                self.found_on_screen = false;
            }
            // The client gave up on the open request.
            Effect::SyncEnded { .. } => self.open = None,
            _ => {}
        }
        Ok(())
    }

    fn check(&self, effects: &[Effect]) -> Result<(), TestCaseError> {
        let kept = self.kept();
        let mut found = numbers(&self.server.head().text);
        found.extend(&kept);
        let gone: Vec<_> = self.alive.difference(&found).collect();
        prop_assert!(gone.is_empty(), "text vanished: {gone:?} {effects:?}");
        let unheard: Vec<_> = self.unheard.difference(&found).collect();
        prop_assert!(unheard.is_empty(), "nobody was told about {unheard:?}");
        let received =
            |number: &&usize| !kept.contains(number) && !self.server.received.contains(number);
        let gone: Vec<_> = self.put_aside.iter().filter(received).collect();
        prop_assert!(
            gone.is_empty(),
            "the other version vanished: {gone:?} {effects:?}"
        );

        let replica = self.replica();
        let readable = replica.and_then(|replica| replica.readable(self.now));
        if self.answer_on_screen {
            let answer = replica.and_then(|replica| replica.answer.as_ref());
            let rows = readable.expect("an answer is on the screen without rows");
            prop_assert!(answer.is_some_and(|a| a.is_shown && a.evidence == rows.evidence));
            let (teams, features) = &self.rights;
            prop_assert!(rows.teams.is_superset(teams) && rows.features.is_superset(features));
        }
        if self.found_on_screen {
            let is_there =
                replica.is_some_and(|replica| replica.search("비밀", self.now).is_some());
            prop_assert!(
                is_there,
                "search results are on the screen without an index"
            );
        }
        let Some(replica) = replica else {
            return Ok(());
        };
        if let Held::Open(unsent) = &replica.unsent {
            let told: BTreeSet<String> = look_at(unsent).merged_with.into_iter().collect();
            let untold: Vec<_> = self.untold.difference(&told).collect();
            prop_assert!(
                untold.is_empty(),
                "nobody was told about the merge with {untold:?}"
            );
        }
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
        self.put_aside.retain(|number| !gone.contains(number));
        gone
    }

    fn reply(&mut self, reply: Reply) -> Result<(), TestCaseError> {
        let Some((epoch, call, command)) = self.open.take() else {
            return Ok(());
        };
        // The answer finds no request when the lease ended first.
        let client = self.on_time();
        let was_open = client.replica(&self.space);
        let was_open = was_open.and_then(|replica| replica.round.as_ref());
        let was_open = was_open.is_some_and(|round| round.open.is_some());
        if let (true, Reply::Failed(Failure::Refused(code)), Action::SubmitGoal(goal)) =
            (was_open, &reply, &command.action)
        {
            let is_definite = matches!(
                code,
                ErrorCode::Invalid | ErrorCode::Denied | ErrorCode::Conflict
            );
            self.goal_ids.get_mut(&goal.request_id).unwrap().1 |= is_definite;
            if *code == ErrorCode::Invalid {
                self.invalid_goals.insert(goal.request_id.clone());
            }
        }
        if let (true, Reply::Failed(Failure::Refused(code)), Action::SaveDraft(save)) =
            (was_open, &reply, &command.action)
        {
            let is_over = matches!(code, ErrorCode::Invalid | ErrorCode::Conflict);
            if is_over {
                self.decision = None;
            }
            let last = self.last_save.as_ref();
            let is_last = last.is_some_and(|last| last.id == save.request_id && !last.has_changed);
            self.is_invalid = *code == ErrorCode::Invalid && is_last;
        }
        let refused_goal = match (&reply, &command.action) {
            (
                Reply::Failed(Failure::Refused(
                    ErrorCode::Invalid | ErrorCode::Denied | ErrorCode::Conflict,
                )),
                Action::SubmitGoal(goal),
            ) if was_open => Some(goal.request_id.clone()),
            _ => None,
        };
        let features = match &reply {
            Reply::Delta(page) if was_open => Some(page.features.clone()),
            _ => None,
        };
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
        if let (Some(id), Some(Held::Open(unsent))) =
            (refused_goal, self.replica().map(|replica| &replica.unsent))
        {
            let item = unsent.goals.iter().find(|item| item.goal.request_id == id);
            let is_open = self.open.as_ref().is_some_and(
                |(_, _, command)| matches!(&command.action, Action::SubmitGoal(goal) if goal.request_id == id),
            );
            let is_free = item.is_none_or(|item| !item.is_sent && item.refused.is_some());
            prop_assert!(is_free || is_open, "refused and still locked: {item:?}");
        }
        if let Some(features) = features {
            self.check_rights(&features)?;
        }
        Ok(())
    }

    /// After any page of the rows, nothing is left that its features do not allow.
    fn check_rights(&self, features: &BTreeSet<Feature>) -> Result<(), TestCaseError> {
        let Some(replica) = self.replica() else {
            return Ok(());
        };
        let (can_read, has_goals) = (
            features.contains(&Feature::Read),
            features.contains(&Feature::Goals),
        );
        let saved = self.disk.get(&self.space);
        let may_stay = |row: &Row| can_read && (has_goals || row.collection != Collection::Goals);
        let on_disk = saved.and_then(|saved| saved.rows.as_ref());
        for rows in replica.rows.iter().chain(on_disk) {
            prop_assert!(rows.rows.values().all(may_stay), "{rows:?}");
            prop_assert!(has_goals || rows.draft.text.is_empty(), "{rows:?}");
            prop_assert!(
                can_read || (rows.targets.is_empty() && rows.zone.is_none()),
                "{rows:?}"
            );
            prop_assert!(features.is_superset(&rows.features), "{rows:?}");
        }
        if let Some(staged) = &replica.staged_rows {
            prop_assert!(staged.upserts.values().all(may_stay), "{staged:?}");
        }
        if !has_goals {
            prop_assert_eq!(&replica.unsent, &Held::default());
            prop_assert!(saved.is_none_or(|saved| saved.unsent == Held::default()));
        }
        if !can_read {
            prop_assert!(replica.index.is_none() && replica.staged_index.is_none());
            prop_assert!(saved.is_none_or(|saved| saved.index.is_none()));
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
            Do::Look(editor) => self.look(usize::from(editor)),
            Do::Type(editor, change) => self.type_text(usize::from(editor), &change)?,
            Do::Resolve(editor, choice) => self.resolve(usize::from(editor), &choice)?,
            Do::Discard => {
                let listed = self.found_in_list();
                let head = numbers(&self.server.head().text);
                let gone = self.unsaved();
                self.put_aside
                    .retain(|number| listed.contains(number) || !gone.contains(number));
                self.forget(|number| {
                    gone.contains(number) && !listed.contains(number) && !head.contains(number)
                });
                self.editors = [None, None];
                self.questions = [None, None];
                let can_discard = self.can_change();
                if can_discard {
                    self.decision = None;
                    self.is_invalid = false;
                    self.untold.clear();
                    self.send(Event::DiscardDraft { space })?;
                    self.hear();
                }
            }
            Do::SeeMerges => {
                let listed = self.found_in_list();
                let Some(Held::Open(unsent)) = self.replica().map(|r| &r.unsent) else {
                    return Ok(());
                };
                let Some(last) = unsent.merges.last().map(|merge| merge.id.clone()) else {
                    return Ok(());
                };
                if !self.can_change() {
                    return Ok(());
                }
                let mut rest = self.unsaved();
                if rest.is_empty() {
                    rest = numbers(&self.server.head().text);
                    // A save that was discarded too late can still become the head.
                    let open = self.open.as_ref().map(|(_, _, command)| &command.action);
                    if let Some(Action::SaveDraft(save)) = open {
                        let saved = numbers(&serde_json::to_string(save).unwrap());
                        rest.retain(|number| saved.contains(number));
                    }
                }
                let is_seen = |number: &usize| listed.contains(number) && !rest.contains(number);
                self.forget(is_seen);
                let only_listed = std::mem::take(&mut self.only_listed);
                self.put_aside.retain(|number| {
                    !is_seen(number) && !(only_listed.contains(number) && listed.contains(number))
                });
                self.untold.clear();
                self.send(Event::MergeSeen { space, last })?;
                self.hear();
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
            Do::Search => {
                let found = self
                    .replica()
                    .and_then(|replica| replica.search("비밀", self.now));
                self.found_on_screen |= found.is_some();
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
            Do::Reads(can_read) => self.server.can_read = can_read,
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
                self.found_on_screen = false;
                self.editors = [None, None];
                self.questions = [None, None];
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
        let last = self.last_save.as_ref().map(|last| &last.id);
        let is_accepted = last.is_some_and(|id| self.server.accepted.contains(id));
        if let Some(text) = self.shown_edit().filter(|_| !is_accepted) {
            self.unheard.extend(removed.intersection(&numbers(&text)));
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
        let before = self.server.head().clone();
        let accepted = self.server.goals.clone();
        let reply = self.server.answer(command);
        let is_new = self.server.head().revision != before.revision;
        if let (true, Action::SaveDraft(save)) = (is_new, &command.action) {
            // Nothing else may take the place of a decision.
            if let Some((_, mine)) = self.decision.take_if(|(head, _)| *head == save.expected) {
                let is_decision = save.text == mine && save.resolution.is_some();
                prop_assert!(
                    is_decision,
                    "the decision about {mine:?} is not sent: {save:?}"
                );
            }
        }
        let (before, after) = (numbers(&before.text), numbers(&self.server.head().text));
        let is_back =
            |number: &&usize| !before.contains(number) && self.removed_by_other.contains(number);
        let returned: Vec<_> = after.iter().filter(is_back).collect();
        prop_assert!(returned.is_empty(), "came back unasked: {returned:?}");
        if let Action::SubmitGoal(goal) = &command.action {
            let twice = accepted
                .iter()
                .find(|(id, title)| **id != goal.request_id && **title == goal.title);
            prop_assert!(twice.is_none(), "the goal runs twice: {twice:?}");
        }
        Ok(reply)
    }

    /// The client after everything ended that is over by now.
    fn on_time(&self) -> Client {
        let env = Env {
            now: self.now,
            id: id(self.step),
        };
        reduce(self.client.clone(), Event::Tick, &env).0
    }

    /// Whether the person can work with the draft now.
    fn can_change(&self) -> bool {
        self.on_time().replica(&self.space).is_some_and(|replica| {
            let rows = replica.readable(self.now);
            rows.is_some_and(|rows| rows.features.contains(&Feature::Goals))
                && matches!(replica.unsent, Held::Open(_))
        })
    }

    fn look(&mut self, editor: usize) {
        self.editors[editor] = self.replica().and_then(|replica| replica.draft(self.now));
        self.questions[editor] = self.draft().question;
    }

    /// Remembers which merges the person has to be told about.
    fn hear(&mut self) {
        self.untold.extend(self.draft().merged_with);
    }

    fn type_text(&mut self, editor: usize, change: &Typing) -> Result<(), TestCaseError> {
        let Some(shown) = self.editors[editor].clone() else {
            return Ok(());
        };
        let text = typed(&shown.text, change, self.step + 1_000);
        self.write(editor, &shown, text)
    }

    /// The person changes the text in an editor.
    fn write(
        &mut self,
        editor: usize,
        shown: &DraftHead,
        text: String,
    ) -> Result<(), TestCaseError> {
        if !self.can_change() {
            self.editors[editor] = None;
            return Ok(());
        }
        let new: Numbers = numbers(&text)
            .difference(&numbers(&shown.text))
            .copied()
            .collect();
        self.replaced(&shown.text, &text);
        let before = self.shown();
        self.send(Event::EditDraft {
            space: self.space.clone(),
            shown: shown.clone(),
            text: text.clone(),
        })?;
        self.changed(&before);
        self.alive.extend(new);
        self.check(&[])?;
        let revision = shown.revision.clone();
        self.editors[editor] = Some(DraftHead { revision, text });
        self.questions[editor] = None;
        Ok(())
    }

    /// What the editor shows while the server does not have it.
    fn shown_edit(&self) -> Option<String> {
        self.shown().filter(|_| !self.draft().texts.is_empty())
    }

    fn shown(&self) -> Option<String> {
        let shown = self.replica().and_then(|replica| replica.draft(self.now));
        shown.map(|shown| shown.text)
    }

    fn changed(&mut self, before: &Option<String>) {
        let shown = self.shown();
        if shown != *before {
            self.is_invalid = false;
            if let Some(last) = &mut self.last_save {
                last.has_changed = shown.as_ref() != Some(&last.result);
            }
        }
    }

    fn resolve(&mut self, editor: usize, choice: &Choice) -> Result<(), TestCaseError> {
        let Some(question) = self.questions[editor].clone() else {
            return Ok(());
        };
        if !self.can_change() {
            return Ok(());
        }
        let pick = |is_theirs: &bool| if *is_theirs { Pick::Theirs } else { Pick::Mine };
        let resolution = match choice {
            Choice::Picks(picks) => {
                let choices = question.conflict.segments.iter();
                let choices = choices.filter(|s| matches!(s, Segment::Choice { .. }));
                Resolution::Picks(
                    picks
                        .iter()
                        .cycle()
                        .map(pick)
                        .take(choices.count())
                        .collect(),
                )
            }
            Choice::Mine => Resolution::Mine,
            Choice::Theirs => Resolution::Theirs,
            Choice::Text(change) => {
                Resolution::Text(typed(&question.mine, change, self.step + 1_000))
            }
        };
        self.decide(editor, &question, resolution)
    }

    fn decide(
        &mut self,
        editor: usize,
        question: &Question,
        resolution: Resolution,
    ) -> Result<(), TestCaseError> {
        let (before, is_sending) = (self.draft(), self.draft().is_sending);
        let is_open = before.question.as_ref() == Some(question);
        let shown = self.shown();
        let (mine, head) = (question.mine.clone(), question.head.clone());
        let result = resolve(Some(&question.conflict), &mine, &head.text, &resolution);
        let result = result.expect("the question can be answered").text;
        if is_open {
            let dropped: Numbers = numbers(&format!("{mine}{}", head.text))
                .difference(&numbers(&result))
                .copied()
                .collect();
            self.forget(|number| dropped.contains(number));
            let own: Numbers = dropped.intersection(&numbers(&mine)).copied().collect();
            self.only_listed.retain(|number| !own.contains(number));
            if is_sending {
                self.only_listed.extend(&own);
            }
            self.put_aside.extend(own);
            let chosen = numbers(&result);
            self.removed_by_other
                .retain(|number| !chosen.contains(number));
            if !is_sending {
                self.decision = Some((head.revision.clone(), mine));
            }
        }
        let effects = self.send(answer_to(self.space.clone(), question, resolution))?;
        let is_refused = effects.iter().any(|effect| {
            matches!(
                effect,
                Effect::Refused {
                    reason: RefusedEvent::NoConflict,
                    ..
                }
            )
        });
        prop_assert_eq!(is_refused, !is_open, "an answer to another question");
        if is_open {
            self.changed(&shown);
            self.alive.extend(numbers(&result));
            self.check(&effects)?;
            prop_assert_eq!(self.shown(), Some(result));
            self.look(editor);
        }
        Ok(())
    }

    /// The numbers in the texts that the server does not have yet.
    fn unsaved(&self) -> Numbers {
        let texts = self.draft().texts.into_iter();
        texts.flat_map(|text| numbers(&text)).collect()
    }

    /// With a healthy server everything that is not invalid arrives.
    fn settle(&mut self) -> Result<(), TestCaseError> {
        self.server.period = 60;
        self.server.can_read = true;
        self.server.has_goals = true;
        self.server.has_team = true;
        if self.client.account.is_none() {
            self.sign_in()?;
        }
        for _ in 0..8 {
            self.now += 1;
            self.act(Do::Sync)?;
            for _ in 0..40 {
                self.act(Do::Answer)?;
            }
            prop_assert!(
                self.open.is_none(),
                "a round without end: {:?}",
                self.client
            );
            self.act(Do::Look(false))?;
            self.act(Do::Resolve(false, Choice::Mine))?;
        }
        let replica = self.replica().expect("no replica");
        prop_assert!(replica.round.is_none() && !replica.is_evidence_open);
        prop_assert!(replica.answer.as_ref().is_none_or(|answer| answer.is_shown));
        let Held::Open(unsent) = &replica.unsent else {
            return Err(TestCaseError::fail("the edits stay sealed"));
        };
        let waits = |id: &RequestId| !self.invalid_goals.contains(id);
        prop_assert!(!unsent.goals.iter().any(|item| waits(&item.goal.request_id)));
        let draft = look_at(unsent);
        if draft.invalid.is_some() {
            prop_assert!(self.is_invalid, "a corrected draft stays: {unsent:?}");
        } else {
            prop_assert!(draft.texts.is_empty(), "the draft stays: {unsent:?}");
            prop_assert_eq!(&replica.draft(self.now).unwrap(), self.server.head());
        }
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
        world.settle()?;
    }
}

/// Single orders of events that lost something before. The checks of the world do the work.
mod scenes {
    use super::*;

    type Outcome = Result<(), TestCaseError>;

    /// A synchronized draft of three lines, open in both editors.
    fn start() -> Result<World, TestCaseError> {
        let mut world = World::new(Space::Personal, true);
        world.server.push("A\nB\nC".to_owned());
        world.sign_in()?;
        world.sync()?;
        world.look(0);
        world.look(1);
        Ok(world)
    }

    /// The person and somebody else changed the first line. Both editors show the question.
    fn asked() -> Result<World, TestCaseError> {
        let mut world = start()?;
        world.type_over(0, "local [1]\nB\nC")?;
        world.other_saves("remote [2]\nB\nC".to_owned());
        world.sync()?;
        world.look(0);
        world.look(1);
        assert!(world.questions[0].is_some());
        Ok(world)
    }

    impl World {
        fn sync(&mut self) -> Outcome {
            self.act(Do::Sync)?;
            self.finish()
        }

        fn finish(&mut self) -> Outcome {
            for _ in 0..12 {
                self.act(Do::Answer)?;
            }
            prop_assert!(self.open.is_none());
            Ok(())
        }

        fn type_over(&mut self, editor: usize, text: &str) -> Outcome {
            let shown = self.editors[editor].clone().unwrap();
            self.write(editor, &shown, text.to_owned())
        }

        fn answer_question(&mut self, editor: usize, resolution: Resolution) -> Outcome {
            let question = self.questions[editor].clone().unwrap();
            self.decide(editor, &question, resolution)
        }

        fn head(&self) -> &str {
            &self.server.head().text
        }
    }

    #[test]
    fn typing_in_an_old_editor_keeps_a_handwritten_decision() -> Outcome {
        let mut world = asked()?;
        world.answer_question(1, Resolution::Text("handwritten [3]\nB\nC".to_owned()))?;
        world.type_over(0, "local [1]\nB\nC! [4]")?;
        world.sync()?;
        prop_assert_eq!(world.head(), "handwritten [3]\nB\nC! [4]");
        world.settle()
    }

    #[test]
    fn an_answer_to_an_old_question_decides_nothing() -> Outcome {
        let mut world = asked()?;
        world.type_over(1, "new local [3]\nB\nC")?;
        world.answer_question(0, Resolution::Theirs)?;
        world.sync()?;
        prop_assert_eq!(world.head(), "remote [2]\nB\nC");
        prop_assert_eq!(world.shown().unwrap(), "new local [3]\nB\nC");
        Ok(())
    }

    #[test]
    fn an_invalid_save_does_not_hold_back_a_later_text() -> Outcome {
        let mut world = start()?;
        world.type_over(0, "local [1]\nB\nC")?;
        world.act(Do::Sync)?;
        world.act(Do::Answer)?;
        world.type_over(0, "corrected [2]\nB\nC")?;
        world.act(Do::Refuse(ErrorCode::Invalid))?;
        world.finish()?;
        world.sync()?;
        prop_assert_eq!(world.head(), "corrected [2]\nB\nC");
        world.settle()
    }

    #[test]
    fn a_decision_is_sent_before_what_was_typed_on_it() -> Outcome {
        let mut world = asked()?;
        world.answer_question(0, Resolution::Theirs)?;
        world.type_over(0, "remote [2]\nB\nC! [3]")?;
        world.act(Do::SeeMerges)?;
        world.sync()?;
        prop_assert!(
            world.server.received.contains(&1),
            "the other version is lost"
        );
        prop_assert_eq!(world.head(), "remote [2]\nB\nC! [3]");
        world.settle()
    }

    #[test]
    fn every_merge_is_listed_when_the_draft_moves_on_twice() -> Outcome {
        let mut world = start()?;
        world.type_over(0, "local [1]\nB\nC")?;
        world.other_saves("A\nfirst [2]\nC".to_owned());
        world.act(Do::Sync)?;
        world.act(Do::Answer)?;
        world.other_saves("A\nsecond [3]\nC".to_owned());
        world.finish()?;
        prop_assert_eq!(world.head(), "local [1]\nsecond [3]\nC");
        prop_assert_eq!(world.draft().merged_with.len(), 2);
        world.settle()
    }

    #[test]
    fn refused_goals_are_free_after_a_denial_without_an_offline_period() -> Outcome {
        for code in [ErrorCode::Invalid, ErrorCode::Denied] {
            let mut world = start()?;
            world.act(Do::Period(0))?;
            world.act(Do::Queue)?;
            world.act(Do::Queue)?;
            world.act(Do::Sync)?;
            world.act(Do::Answer)?;
            world.act(Do::Refuse(ErrorCode::Denied))?;
            world.act(Do::Refuse(code))?;
            world.finish()?;
            world.sync()?;
            world.settle()?;
        }
        Ok(())
    }

    #[test]
    fn a_page_that_ends_rights_takes_everything_that_needs_them() -> Outcome {
        for end in [Do::Goals(false), Do::Reads(false)] {
            let mut world = start()?;
            world.act(Do::Split(true))?;
            world.act(end)?;
            world.act(Do::Sync)?;
            world.act(Do::Answer)?;
            world.act(Do::Lose(false))?;
        }
        Ok(())
    }

    #[test]
    fn search_results_leave_the_screen_with_the_account() -> Outcome {
        let leave: [fn(&mut World) -> Outcome; 2] = [
            |world| world.act(Do::SignOut),
            |world| {
                world.act(Do::Sync)?;
                world.act(Do::Refuse(ErrorCode::Denied))
            },
        ];
        for leave in leave {
            let mut world = start()?;
            world.act(Do::Search)?;
            prop_assert!(world.found_on_screen);
            leave(&mut world)?;
            prop_assert!(!world.found_on_screen);
        }
        Ok(())
    }
}
