"""Trusted personal automation coordinator. Configuration belongs to the operator."""

import hashlib
import hmac
import json
import os
import re
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
from contextvars import ContextVar
from copy import deepcopy
from datetime import datetime
from itertools import islice
from zoneinfo import ZoneInfo

import life_ai
import life_policy
import life_store
import life_writes
import sealed
from life_policy import KNOWLEDGE


def digest(value):
    return hashlib.sha256(
        json.dumps(
            value, sort_keys=True, separators=(",", ":"), allow_nan=False
        ).encode()
    ).hexdigest()


def _canonical_review(review):
    if not isinstance(review, dict) or not isinstance(review.get("action"), dict):
        return review
    action = dict(review["action"])
    for field in ("start", "end"):
        value = action.get(field)
        if isinstance(value, float) and value.is_integer():
            action[field] = int(value)
    return dict(review, action=action)


def _share_write_evidence(existing, incoming):
    """An independently requested action can have several complete proofs."""
    refs = existing.get("goal_sources")
    # The human approves the exact target and action. Additional proofs
    # for that same write may support delivery, but a new ungrounded goal
    # cannot remove the evidence requirement from an approved operation.
    if existing["status"] == "ready" and not incoming:
        return existing
    if existing["status"] not in {"pending", "ready"} or not refs:
        return existing
    if not incoming:
        # The same action was also requested without relying on documents.
        return dict(existing, goal_sources=[])
    groups = refs["alternatives"] if isinstance(refs, dict) else [refs]
    if incoming in groups:
        return existing
    return dict(existing, goal_sources={"alternatives": [*groups, incoming]})


def _write_identity(review):
    action = _canonical_review(review)["action"]
    target = review["target"]
    if action["kind"] == "event":
        target = life_writes.event_destination(target)
    return digest([target, action])


def identifier(value):
    if not isinstance(value, str) or not re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", value):
        raise ValueError("Invalid operation ID")
    return value


class HostRejected(ValueError):
    """The host could not execute a command against its current sources."""


_unavailable_feeds = ContextVar("unavailable_feeds", default=None)
_projection_deadline = ContextVar("projection_deadline", default=None)


@contextmanager
def native_projection_window():
    # Leave room within the shortest native HTTP timeout (18s) for
    # persistence and serialization. Isolate concurrent device requests.
    failures = _unavailable_feeds.set(set())
    token = _projection_deadline.set(time.monotonic() + 13)
    try:
        yield
    finally:
        _projection_deadline.reset(token)
        _unavailable_feeds.reset(failures)


def projection_remaining():
    deadline = _projection_deadline.get()
    return None if deadline is None else max(0, deadline - time.monotonic())


def probe_sources(names, read):
    """Give sibling reads the same budget and return in configuration order."""
    deadline = _projection_deadline.get()
    if deadline is None:
        for name in names:
            yield name, read(name, None)
        return
    # Workers use private snapshot dictionaries and never edit the database.
    # Leave four seconds for the final read with the surviving sources.
    with ThreadPoolExecutor(max_workers=4) as pool:
        pending = iter(names)
        batches = (len(names) + 3) // 4
        while batch := tuple(islice(pending, 4)):
            # Share the remaining window across batches, returning unused
            # time from fast reads to later sources.
            timeout = min(4, (deadline - time.monotonic() - 4) / batches)
            batches -= 1
            if timeout <= 0:
                raise FileExistsError("Feed sync needs a fresh projection window")
            futures = [(name, pool.submit(read, name, timeout)) for name in batch]
            for name, future in futures:
                yield name, future.result()


class Personal:
    def __init__(self, config, authorization):
        self.config = deepcopy(config)
        self.person = identifier(config["person"])
        self.zone = config["zone"]
        ZoneInfo(self.zone)
        self.token = os.environ[config["token_env"]]
        if not re.fullmatch(r"[!-~]{32,}", self.token) or not hmac.compare_digest(
            authorization, "Bearer " + self.token
        ):
            raise PermissionError("Personal authorization failed")
        self.admin = False
        if "directory_file" in self.config:
            import directory

            self.admin = directory.profile(self.config)
        life_policy.enabled(self.config)

    @property
    def enabled(self):
        return life_policy.enabled(self.config)

    def guard(self, feature, team=None):
        if feature not in life_policy.enabled(self.config, team):
            raise PermissionError("Feature disabled")

    def model_config(self, team=None):
        return (
            {"ai": self.config["ai"]}
            if self.config.get("ai") and "ai" in life_policy.enabled(self.config, team)
            else {}
        )

    def scope(self, team=None):
        return "person:" + self.person if team is None else "team:" + identifier(team)

    def edit(self, feature, team=None, outcome="allowed"):
        return life_store.edit(
            self.config,
            audit={"scope": self.scope(team), "feature": feature, "outcome": outcome},
        )

    def audit_log(self, *, team=None, after=0, limit=100, include=None):
        self.guard("audit", team)
        return life_store.audit_log(
            self.config,
            scope=self.scope(team),
            after=after,
            limit=limit,
            include=include,
        )

    def advanced(self, request, *, team=None):
        from advanced import execute

        return execute(self, request, team)

    def validate_goal(self, team, results, *, state=None):
        if state is None:
            with self.read_projection() as current:
                return self.validate_goal(team, results, state=current)
        from advanced import _policy

        enabled = _policy(self, team, "reason")
        for step in results:
            self.guard(step, team)
        references = [
            citation
            for memory in results.get("consolidate", {}).get("memories", [])
            for citation in memory["sources"]
        ]
        references.extend(
            row["citation"]
            for row in results.get("recommend", {}).get("suggestions", [])
        )
        response = self._host(
            state,
            "knowledge",
            team=team,
            denied=sorted(KNOWLEDGE - enabled),
            request={
                "action": "corpus_page",
                "limit": 0,
                "offset": 0,
                "proofs": results["reason"]["evidence"],
                "references": references,
            },
        )
        if "error" in response:
            raise PermissionError("Goal evidence changed")
        return references + [
            proof["citation"] for proof in results["reason"]["evidence"]
        ]

    def _check_references(self, state, references):
        if isinstance(references, dict):
            unavailable = None
            for group in references["alternatives"]:
                try:
                    self._check_references(state, group)
                except PermissionError:
                    continue
                except (HostRejected, KeyError, OSError) as exc:
                    unavailable = exc
                    continue
                return
            if unavailable is not None:
                raise unavailable
            raise PermissionError("Proposal evidence changed")
        if not references:
            return
        from advanced import _policy

        self.guard("goals")
        sources = {ref["source"] for ref in references if ref.get("source")}
        if sources.intersection(_unavailable_feeds.get() or ()):
            raise HostRejected("Evidence unavailable for this projection")
        enabled = _policy(self, None, "reason")
        response = self._host(
            state,
            "knowledge",
            team=None,
            projection_feeds=sources,
            denied=sorted(KNOWLEDGE - enabled),
            request={
                "action": "corpus_page",
                "limit": 0,
                "offset": 0,
                "proofs": [],
                "references": references,
            },
        )
        if "error" in response:
            raise PermissionError("Proposal evidence changed")

    def _approval_check(self, state, references, locks):
        if references:
            from goals import _feed_directories

            for parent in _feed_directories(self, None):
                locks.enter_context(sealed.feed_lock(parent))
            self._check_references(state, references)

    def require(self, *features):
        if not self.enabled.issuperset(features):
            raise PermissionError("Feature disabled")

    def _host(
        self,
        state,
        op,
        *,
        as_of=None,
        projection_feeds=None,
        probe_timeout=None,
        **args,
    ):
        feeds = {}
        if op in {"report", "documents", "knowledge"}:
            scope = (
                self.config
                if args.get("team") is None
                else self.config["teams"][args["team"]]
            )
            import directory

            restrictions = directory.restrictions(self.config, args.get("team"))
            for name, feed in scope.get("feeds", {}).items():
                if projection_feeds is not None and name not in projection_feeds:
                    continue
                rule = restrictions.get(name, {})
                if rule.get("blocked"):
                    continue
                if op == "knowledge":
                    if type(feed.get("knowledge", True)) is not bool:
                        raise ValueError("Invalid knowledge flag")
                    action = args["request"]["action"]
                    if (
                        action in {"remember", "forget", "audit"}
                        or action in args["denied"]
                        or not feed.get("knowledge", True)
                    ):
                        continue
                extract = feed.get("extract", False)
                if type(extract) is not bool:
                    raise ValueError("Invalid extraction flag")
                if op == "documents" and not extract:
                    continue
                try:
                    feed_key = sealed.key(feed)
                except (KeyError, ValueError) as exc:
                    if op != "knowledge" or action != "corpus_page":
                        raise
                    raise HostRejected("Offline feed key unavailable") from exc
                feeds[name] = {
                    "path": feed["path"],
                    "key": list(feed_key),
                    "extract": extract,
                    "excluded": rule.get("documents", []),
                }
        request = {
            "person": self.person,
            "token": self.token,
            "zone": self.zone,
            "snapshot": state["snapshot"],
            "now": int(time.time()) if as_of is None else as_of,
            "feeds": feeds,
            "command": {"op": op, **args},
        }
        timeout = probe_timeout or 90
        deadline = _projection_deadline.get()
        projection = op in {"report", "documents"} or (
            op == "knowledge" and args["request"]["action"] == "corpus_page"
        )
        if deadline is not None and projection:
            # Bound both the initial read and every fallback subprocess.
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise HostRejected("Projection deadline exceeded")
            timeout = min(4, remaining)
        try:
            proc = subprocess.run(
                [self.config["host"]],
                input=json.dumps(request, allow_nan=False).encode(),
                capture_output=True,
                timeout=timeout,
                check=False,
            )
        except subprocess.TimeoutExpired as exc:
            if feeds and projection:
                raise HostRejected("Feed projection timed out") from exc
            raise
        if proc.returncode:
            raise HostRejected("Host rejected command or source")
        output = json.loads(proc.stdout)
        if (
            any(f["excluded"] for f in feeds.values())
            and output.get("document_exclusions") is not True
        ):
            raise PermissionError("Host lacks document restrictions")
        if (
            op == "knowledge"
            and args["request"]["action"] in {"remember", "forget"}
            and "error" not in output["result"]
        ):
            state["knowledge_revision"] = state.get("knowledge_revision", 0) + 1
            state.setdefault("scope_revisions", {})[self.scope(args.get("team"))] = (
                state["knowledge_revision"]
            )
        state["snapshot"] = output["snapshot"]
        return output["result"]

    def knowledge(self, request, *, team=None, request_id=None):
        """Run one scoped request, retaining the decision even on denial."""
        action = request["action"]
        feature = {"remember": "memory", "forget": "memory"}.get(action, action)
        if feature not in KNOWLEDGE or action == "memory":
            raise ValueError("Unknown knowledge action")
        scope = self.scope(team)
        enabled = life_policy.enabled(self.config, team)
        if team is not None and team not in self.config.get("teams", {}):
            raise PermissionError("Team access required")
        audit = {"scope": scope, "feature": feature, "outcome": "allowed"}
        with life_store.edit(self.config, audit=audit) as state:
            if request_id is not None:
                if (
                    team is not None
                    or action != "remember"
                    or request_id != request["key"]
                ):
                    raise ValueError("Invalid remember receipt")
                self.require("memory", "read")
                receipt = "note:" + identifier(request_id)
                previous = state["receipts"].get(receipt)
                if previous:
                    if previous[0] != digest(request):
                        raise FileExistsError("Note request changed")
                    return previous[1]
            response = self._host(
                state,
                "knowledge",
                request=request,
                team=team,
                denied=sorted(KNOWLEDGE - enabled),
            )
            if "error" in response:
                audit["outcome"] = (
                    "denied" if response["error"] == "Unauthorized" else "failed"
                )
            elif action == "resolve" and "learn" in enabled:
                from advanced import observe

                observe(state, scope, request["citation"])
            elif action in {"remember", "forget"}:
                state.get("graphs", {}).pop(scope, None)
                if request_id is not None:
                    state["receipts"][receipt] = [digest(request), response["ok"]]
        if response.get("error") == "Unauthorized":
            raise PermissionError("Agent feature disabled")
        if "error" in response:
            raise ValueError(response["error"])
        return response["ok"]

    def import_snapshot(self, snapshot):
        self.require("local")
        with self.edit("import_snapshot") as state:
            if any(state.values()):
                raise ValueError("Refusing to replace existing personal state")
            state["snapshot"] = snapshot
            self._host(state, "restore")

    def propose(self, operation, change):
        self.require("local")
        with self.edit("propose") as state:
            self._host(state, "propose", id=identifier(operation), change=change)

    def decide(self, operation, expected, *, approve):
        self.require("local")
        if type(approve) is not bool:
            raise ValueError("Explicit decision required")
        with ExitStack() as locks, self.edit("decide") as state:
            pending = self._host(state, "pending")
            if operation not in pending:
                # The ledger keeps completed decisions after the queue drains.
                saved = (
                    state.get("snapshot", {})
                    .get(self.person, {})
                    .get("life", {})
                    .get("proposals", {})
                    .get(operation)
                )
                decision = "Approved" if approve else "Rejected"
                if (
                    not saved
                    or saved["decision"] != decision
                    or saved["change"] != expected
                ):
                    raise FileExistsError("Proposal changed")
            elif pending[operation] != expected:
                raise FileExistsError("Proposal changed")
            sources = state.get("local_goal_sources", {})
            if approve:
                self._approval_check(state, sources.get(operation), locks)
                result = self._host(
                    state, "approve", id=identifier(operation), change=expected
                )
            else:
                result = self._host(state, "reject", id=identifier(operation))
            sources.pop(operation, None)
            return result

    @contextmanager
    def read_projection(self, feature=None, team=None, *, agenda=False):
        # A read-only host may stall on an external source. Never keep the
        # account transaction open during that read or publish a stale result.
        transaction = self.edit(feature, team) if feature else life_store.edit(self.config)
        with transaction as state:
            snapshot = state["snapshot"]
            if team is not None:
                revision = state.get("scope_revisions", {}).get(self.scope(team), 0)
        # Team corpus reads depend on the scoped feeds, never private host data.
        yield {"snapshot": snapshot if team is None else {}}
        with life_store.edit(self.config) as current:
            if team is not None:
                if current.get("scope_revisions", {}).get(self.scope(team), 0) != revision:
                    raise FileExistsError("Team projection changed during sync")
                return

            def inputs(value):
                if not agenda:
                    return value
                # Rust Session::report reads the life ledger and reminder
                # links. Personal notes do not affect the agenda.
                person = value.get(self.person, {})
                ledger = person.get("life", {"entries": {}, "proposals": {}})
                return ledger, person.get("reminders", {})

            if inputs(current["snapshot"]) != inputs(snapshot):
                raise FileExistsError("Projection changed during sync")

    def agenda_reports(self, state, *, weekly=False, as_of=None, full=False):
        """Use only readable feeds, with explicit degradation for agenda consumers."""
        args = dict(weekly=weekly, agenda_only=weekly and not full, as_of=as_of)
        try:
            yield self._host(state, "report", **args), None
            return
        except (ValueError, KeyError, OSError) as exc:
            if not self.config.get("feeds"):
                raise
            failure = type(exc).__name__
        yield self._host(state, "report", projection_feeds=set(), **args), failure

        def read(name, timeout):
            try:
                return self._host(
                    dict(state),
                    "report",
                    projection_feeds={name},
                    probe_timeout=timeout,
                    **args,
                )
            except (ValueError, KeyError, OSError):
                return None

        unavailable = _unavailable_feeds.get()
        for name, report in probe_sources(self.config["feeds"], read):
            if report is not None:
                yield report, failure
            elif unavailable is not None:
                # Do not spend another timeout on this source when the
                # same sync validates pending approvals.
                unavailable.add(name)

    def _workspace_agenda(self, state, weekly):
        reports = self.agenda_reports(state, weekly=weekly, as_of=int(time.time()), full=True)
        report, failure = next(reports)
        if not failure:
            return report
        report["incomplete"] = True
        fields = ("agenda", "completed", "overdue")
        rows = {key: {digest(r["origin"]): r for r in report[key]} for key in fields}
        for partial, _ in reports:
            report["truncated"] |= partial["truncated"]
            for key in fields:
                for row in partial[key]:
                    rows[key][digest(row["origin"])] = row
        for key in fields:
            order = "completed_at" if key == "completed" else "start"
            report[key] = sorted(rows[key].values(), key=lambda row: row[order])
        return report

    def report(self, weekly=False, *, allow_partial=False):
        self.require("read")
        with self.read_projection("report", agenda=True) as state:
            if allow_partial:
                report = self._workspace_agenda(state, weekly)
            else:
                report = self._host(state, "report", weekly=weekly)
        if report.get("incomplete"):
            return report
        if "analyze" in self.enabled:
            report["analysis"] = life_ai.analyze(report)
        if "ai" in self.enabled:
            report["summary"] = life_ai.summarize(self.config, report)
        if "recommend" in self.enabled:
            report["suggestions"] = self.knowledge({"action": "recommend", "limit": 5})[
                "suggestions"
            ]
        return report

    def _documents(self, state, **projection):
        self.require("read", "extract")
        docs = self._host(state, "documents", **projection)
        return {(d["source"], d["item"], d["generation"]): d for d in docs}

    def extract(self):
        with self.edit("extract") as state:
            docs = self._documents(state)
            # Anchor relative dates to the first observation of unchanged text.
            anchors = state.setdefault("anchors", {})
            batches = {}
            now = int(time.time())
            for doc in docs.values():
                fingerprint = digest(
                    [doc[k] for k in ("source", "item", "title", "text")]
                )
                anchor = anchors.setdefault(fingerprint, now)
                batches.setdefault(anchor, []).append(doc)
        results = []
        for anchor, batch in batches.items():
            results.extend(
                life_ai.extract(
                    self.config if "ai" in self.enabled else {},
                    batch,
                    anchor,
                    self.zone,
                )
            )
        with self.edit("extract") as state:
            current = self._documents(state)
            state["proposals"] = {
                k: p
                for k, p in state["proposals"].items()
                if tuple(p["ref"]) in current
            }
            added = []
            for result in results:
                ref = (result["source"], result["item"], result["generation"])
                if ref not in docs or ref not in current:
                    continue
                proposal = {
                    "ref": list(ref),
                    "change": {
                        "Create": {
                            "title": result["title"],
                            "start": result["start"],
                            "end": result["end"],
                            "repeat": "Once",
                            "zone": self.zone,
                        }
                    },
                }
                key = digest([ref[:2], proposal["change"]])
                if key in state["receipts"]:
                    continue
                if state["proposals"].get(key) == proposal:
                    continue
                state["proposals"][key] = proposal
                added.append(key)
            return added

    def pending(self, *, polling=False):
        self.require("read")
        # Validate external evidence outside the account transaction. A
        # separate draft save does not alter the approval projection.
        def inputs(state):
            local = state.get("snapshot", {}).get(self.person, {}).get("life", {}).get("proposals", {})
            refs = state.get("local_goal_sources", {})
            pending = {k: v for k, v in local.items() if v["decision"] == "Pending"}
            return {
                "local": pending,
                "local_goal_sources": {k: refs[k] for k in pending if k in refs},
                "jobs": {k: v for k, v in state.get("jobs", {}).items() if v["status"] == "pending"},
                "proposals": state.get("proposals", {}),
            }

        transaction = life_store.edit(self.config) if polling else self.edit("pending")
        with transaction as state:
            before = inputs(state)
            snapshot = state["snapshot"]
        projection = {**before, "snapshot": snapshot}
        if polling:
            local = {k: v["change"] for k, v in before["local"].items()}
        else:
            local = self._host(projection, "pending")
        result = self.visible_pending(projection, local)
        with life_store.edit(self.config) as current:
            # Only evidence-backed approvals depend on the knowledge snapshot.
            evidence = before["proposals"] or before["local_goal_sources"] or any(
                job.get("goal_sources") for job in before["jobs"].values()
            )
            if inputs(current) != before or (evidence and current["snapshot"] != snapshot):
                raise FileExistsError("Pending approvals changed during sync")
        return result

    def visible_pending(self, state, local):
        result = {
            "local": local if "local" in self.enabled else {},
            "external": {},
            "extracted": {},
        }
        checked = {}

        def visible(refs):
            if not refs:
                return True
            key = digest(refs)
            if key not in checked:
                try:
                    self._check_references(state, refs)
                    checked[key] = True
                except PermissionError:
                    checked[key] = False
                except (HostRejected, KeyError, OSError):
                    # Unavailable evidence cannot authorize a decision. Keep
                    # unrelated approvals usable and retry on the next read.
                    result["incomplete"] = True
                    checked[key] = False
            return checked[key]

        result["local"] = {
            k: v
            for k, v in result["local"].items()
            if visible(state.get("local_goal_sources", {}).get(k))
        }
        if "external" in self.enabled:
            result["external"] = {
                k.removeprefix("write:"): v["review"]
                for k, v in state["jobs"].items()
                if v["status"] == "pending" and visible(v.get("goal_sources"))
            }
        if {"local", "extract"} <= self.enabled and state["proposals"]:
            sources = {p["ref"][0] for p in state["proposals"].values()}
            unavailable = _unavailable_feeds.get() or set()
            if sources & unavailable:
                result["incomplete"] = True
                sources -= unavailable
            try:
                current = self._documents(state, projection_feeds=sources) if sources else {}
            except (HostRejected, KeyError, OSError):
                result["incomplete"] = True
                # A temporarily unavailable feed cannot validate its own
                # suggestions. Keep unrelated approvals and drafts usable.
                def read(name, timeout):
                    try:
                        return self._documents(
                            dict(state), projection_feeds={name}, probe_timeout=timeout
                        ).keys()
                    except (HostRejected, KeyError, OSError):
                        return ()

                current = set()
                if len(sources) > 1:
                    for _, refs in probe_sources(sorted(sources), read):
                        current.update(refs)
            result["extracted"] = {
                k: v
                for k, v in state["proposals"].items()
                if tuple(v["ref"]) in current
            }
        return result

    def decide_extracted(self, key, expected, *, approve):
        self.require("local", "read", "extract")
        if type(approve) is not bool:
            raise ValueError("Explicit decision required")
        with self.edit("decide_extracted") as state:
            if key in state["receipts"]:
                if state["receipts"][key] == [digest(expected), approve]:
                    return
                raise ValueError("Conflicting decision")
            proposal = state["proposals"][key]
            if digest(proposal) != digest(expected):
                raise ValueError("Suggestion changed")
            if approve:
                if tuple(proposal["ref"]) not in self._documents(
                    state, projection_feeds={proposal["ref"][0]}
                ):
                    raise PermissionError("Source no longer available")
                for op in ("propose", "approve"):
                    self._host(state, op, id=key, change=proposal["change"])
            del state["proposals"][key]
            state["receipts"][key] = [digest(expected), approve]

    def _target(self, name):
        self.require("external")
        target = self.config["targets"][name]
        if target["owner"] != "person:" + self.person:
            raise PermissionError("Not a personal target")
        return target

    def propose_export(
        self, operation, name, series, index, *, remote_id=None, etag=None
    ):
        self.require("read", "external")
        with self.edit("propose_export") as state:
            record = self._host(state, "occurrence", series=series, index=index)
        item = record["item"]
        status = record["state"]
        verb = "update" if remote_id is not None else "create"
        if status != "Open":
            verb = "cancel" if status == "Cancelled" else "complete"
        action = {"kind": "event" if item["end"] is not None else "task", "verb": verb}
        if status == "Open":
            action.update(title=item["title"], start=item["start"], end=item["end"])
        if remote_id is not None:
            action["remote_id"] = remote_id
        if etag is not None:
            action["etag"] = etag
        return self._stage(operation, name, action, record)

    def propose_write(self, operation, name, action):
        return self._stage(operation, name, action, None)

    def _stage(self, operation, name, action, record):
        with self.edit("stage") as state:
            return self._stage_in(state, operation, name, action, record)

    def stage_goal(self, state, job):
        """Publish to the approval queue in the same transaction as goal completion."""
        self.guard("goals", None)
        operation = identifier(job["proposal_id"])
        write = job.get("write")
        if job.get("writes") or write is not None:
            # A failed batch is caught by the runner to record the attempt.
            # Publish the candidate queue only after every review has passed.
            queue = state["jobs"].copy()
            active = {
                _write_identity(entry["review"]): key[6:]
                for key, entry in queue.items()
                if key.startswith("write:")
                and entry["status"] not in {"rejected", "not_sent"}
                and "local" not in entry["review"]
            }
            ids = []
            for proposed, item in zip(
                job.get("proposal_ids") or [operation],
                job.get("writes") or [write],
                strict=True,
            ):
                name, action = item["name"], item["action"]
                review = self._stage_in({"jobs": queue}, proposed, name, action, None)
                if action.get("kind") == "event" and action.get("verb") == "create":
                    identity = _write_identity(review)
                    if identity in active and "write:" + proposed not in state["jobs"]:
                        previous = "write:" + active[identity]
                        existing = queue[previous]
                        try:
                            # Unknown or sent operations must always block a
                            # duplicate, even if their evidence has expired.
                            if existing["status"] in {"pending", "ready"}:
                                prior = existing["review"]
                                current = self.config["targets"].get(prior["name"])
                                if current != prior["target"]:
                                    raise PermissionError("Target changed")
                                self._check_references(
                                    state, existing.get("goal_sources")
                                )
                        except PermissionError:
                            # Retire the stale operation only if the entire
                            # replacement batch publishes successfully.
                            queue[previous] = dict(existing, status="rejected")
                        else:
                            queue[previous] = _share_write_evidence(
                                existing, job.get("goal_sources")
                            )
                            del queue["write:" + proposed]
                            proposed = active[identity]
                    active[identity] = proposed
                key = "write:" + proposed
                if key not in state["jobs"] and job.get("goal_sources"):
                    queue[key]["goal_sources"] = job["goal_sources"]
                ids.append(proposed)
            state["jobs"] = queue
            return ids
        self.require("local")
        self._host(state, "propose", id=operation, change=job["change"])
        if job.get("goal_sources"):
            state.setdefault("local_goal_sources", {})[operation] = job["goal_sources"]

    def _stage_in(self, state, operation, name, action, record):
        target = self._target(name)
        life_writes.validate(target, action)
        review = {"name": name, "target": target, "action": deepcopy(action)}
        if record is not None:
            review["local"] = record
        key = "write:" + identifier(operation)
        job = state["jobs"].setdefault(key, {"review": review, "status": "pending"})
        if digest(_canonical_review(review)) != digest(
            _canonical_review(job["review"])
        ):
            raise ValueError("Operation already used")
        return review

    def decide_write(self, operation, expected, *, approve):
        self.require("external")
        if type(approve) is not bool:
            raise ValueError("Explicit decision required")
        key = "write:" + identifier(operation)
        with ExitStack() as locks, self.edit("decide_write") as state:
            job = state["jobs"][key]
            review = job["review"]
            if digest(_canonical_review(expected)) != digest(_canonical_review(review)):
                raise ValueError("Review mismatch")
            if job["status"] != "pending":
                if (job["status"] == "rejected") == approve:
                    raise ValueError("Conflicting decision")
                return job["status"]
            if not approve:
                job["status"] = "rejected"
                return "rejected"
            self._approval_check(state, job.get("goal_sources"), locks)
            if self._target(review["name"]) != review["target"]:
                raise PermissionError("Target changed")
            life_writes.validate(review["target"], review["action"])
            job["status"] = "ready"
            return "ready"

    def dispatch(self, operation):
        key = "write:" + identifier(operation)
        self.require("external")
        with ExitStack() as locks, self.edit("dispatch") as state:
            job = state["jobs"][key]
            if job["status"] != "ready":
                if job["status"] == "sent":
                    return state["receipts"][key]
                raise ValueError("No executable approval")
            self._approval_check(state, job.get("goal_sources"), locks)
            review = job["review"]
            target = self._target(review["name"])
            if target != review["target"]:
                raise PermissionError("Target changed")
            if "local" in review:
                self.require("read")
                origin = review["local"]["item"]["origin"]
                if self._host(state, "occurrence", **origin) != review["local"]:
                    raise ValueError("Local occurrence changed")
            life_writes.validate(target, review["action"])
            job["status"] = "unknown"
        try:
            receipt = life_writes.send(
                target, review["action"], digest([self.person, key])
            )
        except (life_writes.WriteNotStarted, life_writes.StaleCalendarWrite) as error:
            # Preparation can include a read or an OAuth refresh. Preserve
            # concurrent reconciliation and recheck approval on the next tick.
            with self.edit("dispatch") as state:
                current = state["jobs"][key]
                if current["status"] == "unknown" and current["review"] == review:
                    if isinstance(error, life_writes.StaleCalendarWrite):
                        current["status"] = "not_sent"
                        state["receipts"][key] = {"reason": "stale_revision"}
                    else:
                        current["status"] = "ready"
            raise
        with self.edit("dispatch") as state:
            if state["jobs"][key]["status"] != "unknown":
                raise ValueError("Already reconciled")
            state["jobs"][key]["status"] = "sent"
            state["receipts"][key] = receipt
        return receipt

    def withdraw_write(self, operation):
        self.require("external")
        with self.edit("withdraw_write") as state:
            job = state["jobs"]["write:" + identifier(operation)]
            if job["status"] not in {"ready", "pending", "rejected"}:
                raise ValueError("Already dispatched")
            job["status"] = "rejected"

    def reconcile(self, job_key, *, delivered, receipt=None):
        """Record the provider outcome only after independently checking it."""
        self.require("external" if job_key.startswith("write:") else "notify")
        if type(delivered) is not bool or (
            receipt is not None and not isinstance(receipt, dict)
        ):
            raise ValueError("Invalid reconciliation")
        with self.edit("reconcile") as state:
            job = state["jobs"][job_key]
            if job["status"] != "unknown":
                raise ValueError("Only ambiguous delivery can be reconciled")
            job["status"] = "sent" if delivered else "not_sent"
            state["receipts"][job_key] = receipt or {}

    def history(self):
        self.require("read")
        with self.edit("history") as state:
            return {
                k: {"status": v["status"], "receipt": state["receipts"].get(k)}
                for k, v in state["jobs"].items()
            }

    def tick(self):
        from life_delivery import tick

        return tick(self, datetime.now(ZoneInfo(self.zone)))
