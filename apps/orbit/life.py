"""Trusted personal automation coordinator. Configuration belongs to the operator."""

import hashlib
import hmac
import json
import os
import re
import subprocess
import time
from copy import deepcopy
from datetime import datetime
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


def identifier(value):
    if not isinstance(value, str) or not re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", value):
        raise ValueError("Invalid operation ID")
    return value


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

    def audit_log(self, *, team=None, after=0, limit=100):
        self.guard("audit", team)
        return life_store.audit_log(
            self.config, scope=self.scope(team), after=after, limit=limit
        )

    def advanced(self, request, *, team=None):
        from advanced import execute

        return execute(self, request, team)

    def validate_goal(self, team, results, *, state=None):
        if state is None:
            with life_store.edit(self.config) as current:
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

    def require(self, *features):
        if not self.enabled.issuperset(features):
            raise PermissionError("Feature disabled")

    def _host(self, state, op, **args):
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
                feeds[name] = {
                    "path": feed["path"],
                    "key": list(sealed.key(feed)),
                    "extract": extract,
                    "excluded": rule.get("documents", []),
                }
        request = {
            "person": self.person,
            "token": self.token,
            "zone": self.zone,
            "snapshot": state["snapshot"],
            "now": int(time.time()),
            "feeds": feeds,
            "command": {"op": op, **args},
        }
        proc = subprocess.run(
            [self.config["host"]],
            input=json.dumps(request, allow_nan=False).encode(),
            capture_output=True,
            timeout=90,
            check=False,
        )
        if proc.returncode:
            raise ValueError("Host rejected command or source")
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
        state["snapshot"] = output["snapshot"]
        return output["result"]

    def knowledge(self, request, *, team=None):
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
        with self.edit("decide") as state:
            if approve:
                self._host(state, "approve", id=identifier(operation), change=expected)
            else:
                self._host(state, "reject", id=identifier(operation))

    def report(self, weekly=False):
        self.require("read")
        with self.edit("report") as state:
            report = self._host(state, "report", weekly=weekly)
        if "analyze" in self.enabled:
            report["analysis"] = life_ai.analyze(report)
        if "ai" in self.enabled:
            report["summary"] = life_ai.summarize(self.config, report)
        if "recommend" in self.enabled:
            report["suggestions"] = self.knowledge({"action": "recommend", "limit": 5})[
                "suggestions"
            ]
        return report

    def _documents(self, state):
        self.require("read", "extract")
        docs = self._host(state, "documents")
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

    def pending(self):
        self.require("read")
        with self.edit("pending") as state:
            result = {
                "local": self._host(state, "pending"),
                "external": {},
                "extracted": {},
            }
            if "external" in self.enabled:
                result["external"] = {
                    k.removeprefix("write:"): v["review"]
                    for k, v in state["jobs"].items()
                    if v["status"] == "pending"
                }
            if "extract" in self.enabled and state["proposals"]:
                current = self._documents(state)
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
                if tuple(proposal["ref"]) not in self._documents(state):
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
                digest([entry["review"]["target"], entry["review"]["action"]]): key[6:]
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
                    identity = digest([review["target"], action])
                    if identity in active and "write:" + proposed not in state["jobs"]:
                        del queue["write:" + proposed]
                        proposed = active[identity]
                    active[identity] = proposed
                ids.append(proposed)
            state["jobs"] = queue
            return ids
        self.require("local")
        self._host(state, "propose", id=operation, change=job["change"])

    def _stage_in(self, state, operation, name, action, record):
        target = self._target(name)
        life_writes.validate(target, action)
        review = {"name": name, "target": target, "action": deepcopy(action)}
        if record is not None:
            review["local"] = record
        key = "write:" + identifier(operation)
        job = state["jobs"].setdefault(key, {"review": review, "status": "pending"})
        if digest(review) != digest(job["review"]):
            raise ValueError("Operation already used")
        return review

    def decide_write(self, operation, expected, *, approve):
        self.require("external")
        if type(approve) is not bool:
            raise ValueError("Explicit decision required")
        key = "write:" + identifier(operation)
        with self.edit("decide_write") as state:
            job = state["jobs"][key]
            review = job["review"]
            if digest(expected) != digest(review):
                raise ValueError("Review mismatch")
            if job["status"] != "pending":
                if (job["status"] == "rejected") == approve:
                    raise ValueError("Conflicting decision")
                return job["status"]
            if not approve:
                job["status"] = "rejected"
                return "rejected"
            if self._target(review["name"]) != review["target"]:
                raise PermissionError("Target changed")
            job["status"] = "ready"
            return "ready"

    def dispatch(self, operation):
        key = "write:" + identifier(operation)
        self.require("external")
        with self.edit("dispatch") as state:
            job = state["jobs"][key]
            if job["status"] != "ready":
                if job["status"] == "sent":
                    return state["receipts"][key]
                raise ValueError("No executable approval")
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
        receipt = life_writes.send(target, review["action"], digest([self.person, key]))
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
        self.require("schedule")
        from life_delivery import tick

        return tick(self, datetime.now(ZoneInfo(self.zone)))
