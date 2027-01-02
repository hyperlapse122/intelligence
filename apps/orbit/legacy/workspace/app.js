"use strict";
const $ = (s) => document.querySelector(s),
  main = $("#content"),
  notice = $("#notice"),
  dialog = $("dialog"),
  scope = $("#scope");
const esc = (s) =>
  String(s ?? "").replace(
    /[&<>"']/g,
    (c) =>
      ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[
        c
      ],
  );
const icons = {
  team_insights: "M3 3h6v6H3zM15 3h6v6h-6zM9 16h6v5H9zM6 9v4h12V9M12 13v3",
  personal_insights: "M12 21C-9 7 7 0 12 7C17 0 33 7 12 21Z",
  autonomy: "M12 2v4M4 6h16v14H4zM8 11h1M15 11h1M8 16h8",
  conversation: "M3 3h18v13H9l-6 5zM7 8h10M7 12h6",
  admin: "M3 21h18M5 21V4h10v17M15 10h4v11M8 8h4m-4 4h4m-4 4h4",
  search: "M20 20l-5-5 M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0",
  graph: "M12 8v4m-6 4v-4h12v4 M9 3h6v5H9zM3 16h6v5H3zM15 16h6v5h-6z",
  life: "M3 6h18v15H3zM7 3v5m10-5v5M3 11h18M7 15h3m4 0h3",
  goals: "M21 12a9 9 0 1 1-9-9M17 12a5 5 0 1 1-5-5m0 5 8-8m-3 0h3v3",
  pending: "M8 5H4v16h16V5h-4M8 3h8v4H8zM8 14l3 3 5-6",
  policy: "M12 2 4 5v6q0 7 8 11 8-4 8-11V5zM9 12l2 2 4-5",
  audit: "M3 12a9 9 0 1 0 3-6L3 9m0-6v6h6m3-2v6l3 2",
  close: "M6 6l12 12M6 18 18 6",
  plus: "M12 4v16M4 12h16",
  next: "M4 12h16m-6-6 6 6-6 6",
};
const icon = (k) =>
  `<svg viewBox="0 0 24 24" width="21" height="21" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true"><path d="${icons[k]}"/></svg>`;
const pages = {
  search: "지식 검색",
  conversation: "대화와 자료 추가",
  graph: "관계 그래프",
  team_insights: "팀 인사이트",
  life: "내 일정",
  personal_insights: "생활 기록",
  goals: "워크플로 스튜디오",
  autonomy: "자율 연구",
  pending: "승인 요청",
  policy: "기능 권한",
  audit: "활동 기록",
  admin: "조직 관리",
};
let team = null,
  page = "search",
  state,
  epoch = 0,
  active,
  callbacks = [],
  busy = false;
const can = (k) => state.enabled.includes(k);
function button(text, fn, cls = "", symbol = "", accessibleName = "") {
  const id = callbacks.push(fn) - 1;
  return `<button type="button" class="${cls}" data-do="${id}"${accessibleName ? ' aria-label="' + esc(accessibleName) + '"' : ""}>${symbol ? icon(symbol) : ""}${esc(text)}</button>`;
}
const empty = (t) => `<p class="empty">${esc(t)}</p>`;
const row = (a, b = "") =>
  `<div class="row"><div>${a}</div><div class="actions">${b}</div></div>`;
const pretty = (v) => `<pre>${esc(JSON.stringify(v, null, 2))}</pre>`;
function announce(s) {
  const el = dialog.open ? $("#feedback") : notice;
  el.textContent = s;
}
function closeDialog() {
  dialog.close();
  $("#detail").replaceChildren();
}
$("#close").innerHTML = icon("close");
$("#close").onclick = closeDialog;
dialog.addEventListener("cancel", closeDialog);
function show(title, html) {
  $("#heading").textContent = title;
  $("#detail").innerHTML = '<div role="status" id="feedback"></div>' + html;
  if (!dialog.open) dialog.showModal();
}
async function post(path, body) {
  const r = await fetch(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
    signal: active.signal,
  });
  const data = await r.json();
  if (!r.ok) throw new Error(data.error);
  return data;
}
async function api(action, fields = {}) {
  const rev = epoch;
  const evidence = state?.evidence_revision;
  const result = await post("/api", { action, team, ...fields });
  if (rev !== epoch) throw new DOMException("", "AbortError");
  if (action === "run" && result.results && result.evidence_revision) {
    if (evidence !== state.evidence_revision && result.evidence_revision !== state.evidence_revision) {
      // Opaque revisions are unordered. A second source update can precede
      // publication or revoke the answer while it is in flight.
      const observed = state.evidence_revision;
      const latest = await api("activity");
      if (rev !== epoch || observed !== state.evidence_revision ||
          latest.evidence_revision !== result.evidence_revision ||
          latest.revision !== state.directory_revision ||
          JSON.stringify(latest.permissions) !== JSON.stringify(state.enabled))
        throw new DOMException("", "AbortError");
    }
    state.evidence_revision = result.evidence_revision;
    return result;
  }
  if (evidence !== state?.evidence_revision &&
      ["autonomy", "search", "ask", "hybrid", "reason", "resolve", "recommend", "run", "result", "goals", "chat", "chat_history"].includes(action))
    throw new DOMException("", "AbortError");
  return result;
}
async function task(fn) {
  if (busy) return announce("다른 요청을 처리하고 있어요. 완료 후 다시 시도해 주세요.");
  const rev = epoch;
  busy = true;
  announce("처리 중…");
  try {
    await fn();
  } catch (err) {
    if (err.name === "AbortError" || rev !== epoch) return;
    const errors = {
      forbidden: scope.disabled
        ? "세션을 확인할 수 없습니다. 터미널에 표시된 연결 주소를 여세요."
        : "접근 권한이 없습니다. 작업 공간과 권한을 확인하세요.",
      stale: "다른 곳에서 변경했습니다. 화면을 새로 고친 뒤 다시 검토하세요.",
      invalid_request:
        "요청을 처리하지 못했습니다. 입력값과 원본 상태를 확인하세요.",
      unauthorized: "세션이 만료되었습니다. 터미널에서 새 연결 주소를 여세요.",
    };
    announce(
      errors[err.message] ||
        "처리 결과를 확인할 수 없습니다. 연결과 활동 기록을 확인하세요.",
    );
  } finally {
    if (rev === epoch) {
      busy = false;
      if (notice.textContent === "처리 중…") notice.textContent = "";
      if (dialog.open && $("#feedback")?.textContent === "처리 중…")
        announce("");
    }
  }
}
document.addEventListener("click", (e) => {
  const btn = e.target.closest("[data-do]");
  if (btn) task(() => callbacks[btn.dataset.do]({ currentTarget: btn }));
});
function form(id, fn) {
  $(id).onsubmit = (e) => {
    e.preventDefault();
    const v = Object.fromEntries(new FormData(e.target));
    task(() => fn(v));
  };
}
function reset() {
  epoch++;
  clearTimeout(timer);
  previous = null;
  renderedApprovals = null;
  $("#live").replaceChildren();
  active?.abort();
  active = new AbortController();
  busy = false;
  callbacks = [];
  closeDialog();
  main.replaceChildren();
  notice.textContent = "";
  $("#tools").replaceChildren();
  $("#tools").inert = false;
}
function shell() {
  scope.innerHTML = [
    [null, "개인 · " + state.person],
    ...state.teams.map((t) => [t, "팀 · " + t]),
  ]
    .map(
      ([id, label]) =>
        `<option value="${esc(id)}" ${team === id ? "selected" : ""}>${esc(label)}</option>`,
    )
    .join("");
  scope.disabled = false;
  $("#logout").hidden = false;
  $("nav").innerHTML = Object.keys(pages)
    .filter((k) => k !== "personal_insights" || !team)
    .filter((k) => k !== "team_insights" || team)
    .filter((k) => k !== "admin" || (state.admin && !team))
    .filter((k) => !team || !["life", "pending"].includes(k))
    .map((k) => {
      const group = {
        search: "지식",
        life: "실행",
        policy: "관리",
        goals: team ? "실행" : "",
      }[k];
      return `${group ? "<small>" + group + "</small>" : ""}<button data-page="${k}" ${page === k ? 'aria-current="page"' : ""}>${icon(k)}${pages[k]}</button>`;
    })
    .join("");
  $("#crumb").textContent =
    (state.organization ? state.organization + " / " : "") +
    (team ? "팀 · " + team : "개인") +
    "  /  " +
    pages[page];
  document.title = pages[page] + " · Intelligence Orbit";
}
$("nav").onclick = (e) => {
  const key = e.target.closest("[data-page]")?.dataset.page;
  if (key) go(key);
};
scope.onchange = () => {
  auditAfter = 0;
  team = scope.value || null;
  go("search");
};
$("#logout").onclick = async () => {
  reset();
  try {
    await post("/logout", {});
  } finally {
    location.replace("/");
  }
};
async function go(key, message = "") {
  reset();
  page = key;
  $("nav").replaceChildren();
  scope.disabled = true;
  $("#crumb").textContent = "작업 공간";
  task(async () => {
    const rev = epoch;
    try {
      state = await api("bootstrap");
    } catch (error) {
      if (rev !== epoch || !team || error.message !== "forbidden") throw error;
      team = null;
      auditAfter = 0;
      return go("search", "팀에 접근할 수 없어 개인 작업 공간으로 돌아왔습니다.");
    }
    shell();
    timer = setTimeout(() => watch(epoch), 1500);
    main.innerHTML = `<h1>${pages[key]}</h1><div id="view"></div>`;
    main.focus({ preventScroll: true });
    if ((key === "life" || key === "pending") && !can("read")) {
      $("#view").textContent = "일정과 승인 요청을 보려면 읽기 권한이 필요합니다.";
      return;
    }
    // Keep navigation available while the page initializes. A detached
    // view must never re-enable the next page's controls.
    const view = $("#view");
    const tools = $("#tools");
    tools.inert = true;
    view.inert = true;
    view.ariaBusy = "true";
    try {
      await { search, team_insights, personal_insights, autonomy, conversation, graph, life, goals, pending, policy, audit, admin }[key]();
    } finally {
      if (rev === epoch) tools.inert = false;
      view.inert = false;
      view.ariaBusy = "false";
    }
    announce(message);
  });
}
function evidence(items) {
  return items
    .map((x) =>
      row(
        `<small>${esc(x.citation.source || "개인 메모")} · ${esc(x.citation.id)}</small><p class="copy">${esc(x.quote || x.evidence)}</p>`,
        can("resolve")
          ? button("원문 보기", async ({ currentTarget: trigger }) => {
              const container = trigger.closest("dialog .row");
              if (container && trigger.getAttribute("aria-expanded") === "true") {
                container.querySelector(".source-text")?.remove();
                trigger.setAttribute("aria-expanded", "false");
                trigger.textContent = "원문 보기";
                return;
              }
              const doc = await api("resolve", { citation: x.citation });
              if (!trigger.isConnected) return;
              if (container) {
                const source = document.createElement("div");
                source.className = "source-text";
                source.setAttribute("role", "region");
                source.setAttribute("aria-label", doc.title || x.citation.id);
                source.tabIndex = -1;
                source.innerHTML = `<strong>${esc(doc.title || x.citation.id)}</strong><p class="copy">${esc(doc.text)}</p>`;
                container.firstElementChild.append(source);
                trigger.setAttribute("aria-expanded", "true");
                trigger.textContent = "원문 닫기";
                source.focus();
                return;
              }
              show(
                doc.title || x.citation.id,
                `<p class="copy">${esc(doc.text)}</p>`,
              );
            })
          : "",
      ),
    )
    .join("");
}
function formIntent() {
  let key, id;
  return (fields) => {
    const next = JSON.stringify(fields);
    if (next !== key) {
      id = crypto.randomUUID().replaceAll("-", "");
      key = next;
    }
    return { ...fields, request_id: id };
  };
}
function changedSinceSubmit(editor, submitted) {
  return !editor.isConnected || Object.entries(submitted).some(
    ([key, value]) => editor.elements.namedItem(key)?.value !== value,
  );
}
function note() {
  let intent = formIntent();
  show(
    "개인 메모 추가",
    `<form id="note" class="stack"><label>제목<input name="key" required maxlength="64"></label><label>내용<textarea name="value" required></textarea></label><button class="primary">저장</button></form>`,
  );
  form("#note", async (v) => {
    const editor = $("#note");
    await api("remember", intent(v));
    intent = formIntent();
    if (changedSinceSubmit(editor, v))
      return announce("이전 메모를 저장했어요. 새로 입력한 내용은 아직 저장되지 않았어요.");
    go("search", "메모를 저장했습니다.");
  });
}
async function search() {
  if (!team && can("memory"))
    $("#tools").innerHTML = button("메모 추가", note, "primary", "plus");
  if (!can("ask")) {
    $("#view").innerHTML = empty("기능 권한에서 검색을 켜세요.");
    return;
  }
  const sources = [...(!team ? ["개인 메모"] : []), ...state.sources];
  main.innerHTML = `<div class="searchhome"><h1>무엇을 찾고 있나요?</h1>
 <form id="find"><div class="search">${icon("search")}<input type="search" name="query" required maxlength="4096" aria-label="검색어" placeholder="키워드나 질문을 입력하세요"><button class="primary">검색 ${icon("next")}</button></div>
 <div class="mode"><label><input type="radio" name="mode" value="search" checked>통합 검색</label>${["index","graph","resolve"].every(can) ? '<label><input type="radio" name="mode" value="hybrid">관련 문서</label>' : ""}${["reason","index","graph","resolve"].every(can) ? '<label><input type="radio" name="mode" value="reason">관계 따라 찾기</label>' : ""}</div></form>
 <div id="results"><h2>검색 범위</h2><div class="sources">${sources.map((x) => `<span class="source">${esc(x)}</span>`).join("") || empty("연결된 자료가 없습니다.")}</div><div id="tips"></div></div></div>`;
  const finder = $("#find");
  function lockSearch(locked) {
    finder.elements.query.readOnly = locked;
    for (const control of finder.querySelectorAll("button, input[type=radio]"))
      control.disabled = locked;
    finder.setAttribute("aria-busy", String(locked));
  }
  finder.oninput = () => $("#results").replaceChildren();
  form("#find", async (v) => {
    $("#results").replaceChildren();
    lockSearch(true);
    let r;
    try {
      r = await api(v.mode, { query: v.query.trim() });
    } finally {
      lockSearch(false);
    }
    if (finder.elements.query.value !== v.query || finder.elements.mode.value !== v.mode) return;
    if (v.mode === "hybrid") {
      $("#results").innerHTML = r.items.map(doc =>
        row(`<small>${esc(doc.source)}</small><h3>${esc(doc.title)}</h3><p class="copy">${esc(doc.text)}</p>`)
      ).join("") || empty("관련 문서가 없습니다.");
      return;
    }
    const conflict = r.conflicts?.length;
    $("#results").innerHTML =
      `<h2>${conflict ? "서로 다른 근거가 있습니다" : r.abstained ? "답변을 찾지 못했습니다" : "검색 결과"}</h2>
 <p class="copy">${esc(r.text || r.answer)}</p>${r.truncated ? "<p>일부 자료만 확인했습니다.</p>" : ""}
 ${r.evidence.length ? "<h2>근거 문서</h2>" + evidence(r.evidence) : empty("다른 검색어나 문서에 나온 이름을 입력하세요.")}`;
  });
  if (can("recommend")) {
    lockSearch(true);
    try {
      const r = await api("recommend");
      if (r.suggestions.length && $("#tips"))
        $("#tips").innerHTML = "<h2>추천 자료</h2>" + evidence(r.suggestions);
    } finally {
      lockSearch(false);
    }
  }
}
const fmt = (sec, zone = state.zone, timeStyle = "short") =>
  new Date(sec * 1000).toLocaleString("ko-KR", {
    timeZone: zone,
    dateStyle: "medium",
    timeStyle,
  });
function approvalTime(seconds, zone) {
  const offset = new Intl.DateTimeFormat("en", {
    timeZone: zone, timeZoneName: "longOffset",
  }).formatToParts(new Date(seconds * 1000)).find((part) => part.type === "timeZoneName");
  return fmt(seconds, zone, "medium") + " " + offset.value;
}
function validLocalTimes(form) {
  for (const input of form.querySelectorAll('input[type="datetime-local"]:enabled')) {
    if (!input.value) continue;
    const seconds = Date.parse(input.value) / 1000;
    const requested = input.value.length === 16 ? input.value + ":00" : input.value;
    if (!Number.isFinite(seconds) || localTime(seconds) !== requested) {
      input.focus();
      announce("기기 시간대에 존재하지 않는 시각입니다. 다른 시각을 입력하세요.");
      return false;
    }
  }
  return true;
}
function schedule() {
  show(
    "일정 제안",
    `<form class="stack" id="schedule"><label>제목<input name="title" maxlength="200" required></label><small>입력 시간대 · ${esc(Intl.DateTimeFormat().resolvedOptions().timeZone)}</small>
 <label>시작<input type="datetime-local" name="start" required></label><label>종료 · 비워 두면 할 일로 등록<input type="datetime-local" name="end"></label>
 <label>반복<select name="repeat"><option value="Once">반복 안 함</option><option value="DailyForever">매일</option><option value="WeeklyForever">매주</option></select></label>
 <button class="primary">승인 목록에 추가</button></form>`,
  );
  let intent = formIntent();
  form("#schedule", async (v) => {
    if (!validLocalTimes($("#schedule"))) return;
    const start = Date.parse(v.start) / 1000,
      end = v.end ? Date.parse(v.end) / 1000 : null;
    if (end !== null && !(end > start)) {
      announce("종료 시간을 시작 시간보다 늦게 설정하세요.");
      return;
    }
    const editor = $("#schedule");
    await api("propose", intent({ ...v, start, end }));
    intent = formIntent();
    if (changedSinceSubmit(editor, v))
      return announce("이전 일정을 제안했어요. 새로 입력한 내용은 아직 전송되지 않았어요.");
    go("pending", "일정을 제안했습니다. 승인하면 개인 일정에 추가됩니다.");
  });
}
let weekly = false;
async function life() {
  if (can("local"))
    $("#tools").innerHTML = button("일정 제안", schedule, "primary", "plus");
  $("#tools").insertAdjacentHTML(
    "beforeend",
    button(weekly ? "오늘 보기" : "주간 보기", () => {
      weekly = !weekly;
      go("life");
    }),
  );
  const r = await api("life", { weekly });
  const list = (items, done = false) =>
    items
      .map((e) => {
        const stage = (operation) => {
          const intent = formIntent();
          return async () => {
            await api("occurrence", intent({ origin: e.origin, operation }));
            go("pending", e.title + " 변경을 제안했습니다.");
          };
        };
        const buttons =
          !done && can("local") && e.origin?.series
            ? (e.end ? "" : button("완료 제안", stage("Complete"))) +
              button("취소 제안", stage("Cancel"))
            : "";
        return row(
          `<strong>${esc(e.title)}</strong><p>${fmt(e.start)}${e.end ? " – " + fmt(e.end) : ""}</p>`,
          buttons || esc(e.source || ""),
        );
      })
      .join("");
  $("#view").innerHTML =
    `<p class="muted">${fmt(r.start)} ~ ${fmt(r.end)} · ${esc(state.zone)}</p>
 ${r.incomplete ? '<p role="status">일부 자료를 불러오지 못했습니다. 확인된 일정만 표시합니다.</p>' : ""}
 ${r.overdue.length ? "<h2>기한이 지난 일</h2>" + list(r.overdue) : ""}
 <h2>${weekly ? "이번 주" : "오늘"} 일정</h2>${list(r.agenda) || empty("예정된 일정이 없습니다.")}
 <h2>완료한 일</h2>${list(r.completed, true) || empty("완료한 일이 없습니다.")}
 ${r.truncated ? "일부 일정만 표시합니다." : ""}${button("승인 요청 보기", () => go("pending"), "quiet", "next")}`;
}
const kinds = {
  local: "개인 일정",
  extracted: "자료에서 추출",
  external: "외부 서비스",
};
async function pending() {
  const { titles = {}, approval_revision, incomplete, ...data } = await api("pending", { with_revision: true });
  if (approval_revision) renderedApprovals = approval_revision;
  const warning = incomplete ? "<p role=status>일부 출처를 확인하지 못해 승인 요청이 누락될 수 있습니다. 다시 불러와 주세요.</p>" : "";
  $("#view").innerHTML = warning +
    Object.entries(data)
      .flatMap(([kind, items]) =>
        Object.entries(items).map(([id, expected]) => {
          const event = (expected.change || expected).Create;
          const label =
            event?.title ||
            expected.action?.title ||
            expected.name ||
            (expected.Cancel
              ? "일정 취소"
              : expected.Complete
                ? "할 일 완료"
                : id);
          const context = titles[id]
            ? "<p>" +
              esc(titles[id]) +
              " · " +
              ((expected.Complete || expected.Cancel).index + 1) +
              "번째 일정</p>"
            : "";
          const zone = event?.zone || state.zone;
          const details =
            kind === "external" &&
            expected.action?.kind === "event" &&
            ["create", "update"].includes(expected.action.verb)
              ? eventSummary(expected)
              : event
                ? `<p>${approvalTime(event.start, zone)}${event.end != null ? " – " + approvalTime(event.end, zone) : ""} · ${esc(zone)}</p>`
                : context;
          function review() {
            const decide = (approve) => async () => {
              await api("decide", { kind, id, expected, approve });
              go(
                "pending",
                approve
                  ? kind === "external"
                    ? "승인했습니다. 외부 전송 대기 중입니다."
                    : "승인했습니다."
                  : "거절했습니다.",
              );
            };
            show(
              kinds[kind] + " 검토",
              `<h3>${esc(label)}</h3>${details}<p>${kind === "external" ? "승인하면 예약 작업이 아래 대상에 변경 내용을 전송합니다." : "승인하면 아래 변경 사항을 개인 일정에 적용합니다."}</p>${pretty(expected)}<div class="actions">${button("거절", decide(false))}${button("승인", decide(true), "primary")}</div>`,
            );
          }
          return row(
            `<small>${kinds[kind]}</small><h3>${esc(label)}</h3>${details}`,
            button("검토", review),
          );
        }),
      )
      .join("") || empty("검토할 요청이 없습니다.");
}
const statusNames = {
  pending: "대기 중",
  running: "실행 중",
  completed: "완료",
  cancelled: "취소됨",
  expired: "기한 만료",
  exhausted: "예산 소진",
};
const stepNames = {
  reason: "근거를 찾아 답변 작성",
  consolidate: "관련 지식 통합",
  recommend: "자료 추천",
  propose: "승인 요청 생성",
};
const outcomes = {
  completed: "완료",
  permission_denied: "권한 부족",
  step_failed: "단계 실행 실패",
  interrupted: "실행 중단",
};
const localTime = (seconds) => {
  if (seconds == null) return "";
  const date = new Date(seconds * 1000);
  return new Date(date.getTime() - date.getTimezoneOffset() * 60000)
    .toISOString()
    .slice(0, 19);
};
function draftSeconds(input) {
  // A repeated wall time cannot identify which UTC offset the draft used.
  const original = Number(input.dataset.epoch);
  const wall = input.value.length === 16 ? input.value + ":00" : input.value;
  if (Number.isFinite(original) && localTime(original) === wall) return original;
  return Date.parse(input.value) / 1000;
}
function eventSummary(write) {
  const { title, start, end } = write.action;
  const date = (time) =>
    new Date(time * 1000).toLocaleString("ko-KR", {
      timeZone: state.zone,
      timeZoneName: "longOffset",
      year: "numeric",
      month: "long",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hourCycle: "h23",
    });
  return `<p>대상 캘린더 · <strong>${esc(write.name)}</strong></p>
    <p>${write.action.verb === "update" ? "변경할 일정" : "추가할 일정"} · ${esc(title)}</p>
    <p>시작 · ${date(start)}<br>종료 · ${date(end)}</p>`;
}

function studio() {
  $("#view").innerHTML = `<div id="studio">
    <div>
      <div id="conversation" role="log" aria-label="워크플로 대화"></div>
      <form id="composer">
        <label for="message">어떤 작업을 맡길까요?</label>
        <textarea id="message" name="message" required maxlength="4000" placeholder="지난 회의에서 결정한 사항을 정리하고 관련 자료를 추천해 줘"></textarea>
        <div class="bar"><small>${team ? "팀 자료만 읽습니다." : "초안을 만들 때는 작업을 실행하지 않습니다."}</small>
        <button class="primary">초안 만들기 ${icon("next")}</button></div>
      </form>
    </div>
    <div id="editor"></div>
  </div>
  <div class="bar runs"><h2>실행 기록</h2>${button("새로 고침", goals)}</div>
  <div id="runs"></div>`;
  let draft, submission;
  if (!["reason","index","graph","resolve","ask"].every(can)) {
    $("#studio").innerHTML = empty("새 워크플로를 만들려면 검색과 관계 추론 권한이 필요합니다.");
    return;
  }
  const composer = $("#composer");
  const conversation = $("#conversation");

  function readPlan() {
    const fields = new FormData($("#goal"));
    const query = fields.get("query").trim();
    const starts = $("#goal").querySelectorAll('[name="start"]:enabled');
    const ends = $("#goal").querySelectorAll('[name="end"]:enabled');
    const writes = fields.getAll("target").map((name, i) => ({
      name,
      action: {
        kind: "event",
        verb: "create",
        title: fields.getAll("eventTitle")[i].trim(),
        start: draftSeconds(starts[i]),
        end: draftSeconds(ends[i]),
      },
    }));
    return {
      query,
      steps: [...draft.steps],
      ...(writes.length > 1 ? { writes } : { write: writes[0] ?? null }),
    };
  }

  function updateBudget() {
    const enabled = $("#include-event")?.checked;
    const count = enabled ? $("#event-list").children.length : 0;
    const available = Math.max(0, Math.min(state.limits.events, state.limits.budget - draft.steps.length));
    if ($("#include-event")) {
      $("#add-event").disabled = count >= available;
      $("#event-limit").textContent = `현재 실행 순서로 최대 ${available}개까지 제안할 수 있습니다. 승인한 일정만 외부 캘린더에 전송됩니다.`;
      $("#include-event").disabled = !enabled && !available;
    }
    const remaining = state.limits.budget - draft.steps.length - count;
    $("#steps").querySelectorAll("[data-add]").forEach((btn) => {
      btn.disabled = remaining <= 0;
    });
    const over = remaining < 0 || count > state.limits.events;
    $("#goal .primary").disabled = over;
    $("#budget-status").textContent = over
      ? "실행 한도를 초과했습니다. 단계나 일정을 줄여 주세요."
      : `실행 한도 ${state.limits.budget}단계 중 ${draft.steps.length + count}단계를 사용합니다.`;
  }

  function initEvents(writes) {
    const panel = $("#event"),
      list = $("#event-list"),
      add = $("#add-event");
    function renumber() {
      [...list.children].forEach((item, i) => {
        item.querySelector("legend").textContent = "일정 " + (i + 1);
        item
          .querySelector("button")
          .setAttribute("aria-label", "일정 " + (i + 1) + " 삭제");
      });
      updateBudget();
    }
    function append(write) {
      const event = write?.action;
      const target =
        write?.name ?? (draft.targets.length === 1 ? draft.targets[0] : "");
      list.insertAdjacentHTML(
        "beforeend",
        `<fieldset class="event-row stack">
          <legend></legend>
          <label>대상 캘린더<select name="target" required><option value="">선택하세요</option>${draft.targets.map((name) => `<option ${name === target ? "selected" : ""} value="${esc(name)}">${esc(name)}</option>`).join("")}</select></label>
          <label>일정 제목<input name="eventTitle" required maxlength="200" pattern=".*\\S.*" value="${esc(event?.title)}"></label>
          <label>시작<input type="datetime-local" step="1" required name="start" value="${localTime(event?.start)}"></label>
          <label>종료<input type="datetime-local" step="1" required name="end" value="${localTime(event?.end)}"></label>
          <button type="button" data-remove-event>일정 삭제</button>
        </fieldset>`,
      );
      const item = list.lastElementChild;
      if (event) {
        for (const key of ["start", "end"]) {
          item.querySelector(`[name=${key}]`).dataset.epoch = event[key];
        }
      }
      item.oninput = () =>
        item.querySelector("[name=end]").setCustomValidity("");
      item.querySelector("button").onclick = () => {
        const next = item.nextElementSibling ?? item.previousElementSibling;
        item.remove();
        renumber();
        if (next) next.querySelector("input").focus();
        else {
          $("#include-event").checked = false;
          toggle();
          $("#include-event").focus();
        }
      };
      renumber();
      return item;
    }
    function toggle() {
      panel.disabled = panel.hidden = !$("#include-event").checked;
      if (!panel.hidden && !list.children.length) append();
      updateBudget();
    }
    writes.forEach(append);
    add.onclick = () => append().querySelector("input").focus();
    $("#include-event").onchange = toggle;
    toggle();
  }

  function duplicateEvent(events, groups = {}) {
    const seen = new Set();
    return events.findIndex(({ name, action }) => {
      const target = Object.hasOwn(groups, name) ? groups[name] : name;
      const key = JSON.stringify([target, action]);
      if (seen.has(key)) return true;
      seen.add(key);
      return false;
    });
  }

  function validatedPlan() {
    if (!validLocalTimes($("#goal"))) return null;
    const plan = readPlan();
    const events = plan.writes ?? (plan.write ? [plan.write] : []);
    const invalid = events.findIndex(
      ({ action }) => !(action.end > action.start),
    );
    if (invalid >= 0) {
      const end = document.querySelectorAll("#event [name=end]")[invalid];
      end.setCustomValidity("시작 시간보다 늦은 종료 시간을 입력하세요.");
      end.reportValidity();
      return null;
    }
    return plan;
  }

  form("#composer", async ({ message }) => {
    if (!message.trim()) {
      $("#message").focus();
      return announce("맡길 작업을 입력하세요.");
    }
    if (draft && !$("#goal").reportValidity()) return;
    const previous = draft ? validatedPlan() : undefined;
    if (draft && !previous) return;
    if (previous && !previous.write && !previous.writes &&
        (draft.write || draft.writes || draft.calendar_cleared)) {
      previous.calendar_cleared = true;
    }
    if (draft?.pending_date && previous.query === draft.query) previous.pending_date = draft.pending_date;
    if (draft?.pending_event && previous.query === draft.query &&
        !previous.calendar_cleared) previous.pending_event = draft.pending_event;
    const title = draft && $("#goal [name=title]").value;
    const editor = $("#editor");
    editor.inert = true;
    composer.inert = true;
    try {
      const next = await api("draft", { message, previous });
      if (next.keep_editor) return announce(next.reply);
      draft = next;
      const edited = previous?.writes ?? (previous?.write ? [previous.write] : []);
      const replaced = draft.retargeted && edited.length === 1 && draft.write &&
        draft.targets.includes(draft.write.name);
      if (!team && !draft.calendar_cleared && !replaced && edited.some((event) => !draft.targets.includes(event.name))) {
        // Keep unsaved edits visible. The required select stays blank until
        // the user removes or explicitly retargets each retired destination.
        draft.writes = edited;
        draft.write = null;
        draft.reply = "사용할 수 없는 캘린더가 있어요. 대상을 다시 선택하거나 해당 일정을 삭제해 주세요.";
      }
      if (previous?.calendar_cleared && !draft.pending_event && !draft.write && !draft.writes)
        draft.calendar_cleared = true;
    } finally {
      composer.inert = editor.inert = false;
    }
    conversation.insertAdjacentHTML(
      "beforeend",
      `<p class="copy request">${esc(message)}</p><p class="copy">${esc(draft.reply)}</p>`,
    );
    conversation.scrollTop = conversation.scrollHeight;
    composer.reset();
    $("#composer label").textContent = "무엇을 바꿀까요?";
    $("#message").placeholder = "추천 단계를 빼 줘";
    $("#composer button").textContent = "초안 수정";
    $("#composer button").className = "";
    $("#studio").classList.add("editing");
    const writes = draft.writes ?? (draft.write ? [draft.write] : []);
    editor.innerHTML = `<h2 tabindex="-1">실행 초안</h2>
      <form class="stack" id="goal">
      <label>워크플로 이름<input name="title" required maxlength="120" pattern=".*\\S.*" value="${esc(title ?? Array.from(draft.query).slice(0, 40).join(""))}"></label>
      <label>질문<textarea required name="query" maxlength="4096">${esc(draft.query)}</textarea></label>
      <div id="steps"></div>
      <small id="budget-status" role="status"></small>
      ${
        team
          ? ""
          : draft.targets.length || writes.length
            ? `
        <label class="include"><input type="checkbox" id="include-event" ${writes.length ? "checked" : ""}>캘린더에 일정 추가 제안</label>
        <fieldset class="stack" id="event">
          <legend>일정 정보 · ${esc(Intl.DateTimeFormat().resolvedOptions().timeZone)}</legend>
          <div class="stack" id="event-list"></div>
          <button type="button" id="add-event">일정 하나 더 추가</button>
          <small id="event-limit"></small>
        </fieldset>`
            : "<small>일정을 제안할 수 있는 캘린더가 없습니다.</small>"
      }
      <button class="primary">실행 계획 검토</button>
      </form>`;
    if ($("#include-event")) initEvents(writes);
    renderSteps();
    $("#editor h2").focus();
    form("#goal", ({ title }) => {
      const plan = validatedPlan();
      if (!plan) return;
      if (!plan.query) {
        $("#goal textarea").focus();
        return announce("질문을 입력하세요.");
      }
      const events = plan.writes ?? (plan.write ? [plan.write] : []);
      const duplicate = duplicateEvent(events, draft.target_groups);
      if (duplicate >= 0) {
        document
          .querySelectorAll("#event [name=eventTitle]")
          [duplicate].focus();
        return announce(
          `일정 ${duplicate + 1}이 앞선 일정과 같습니다. 내용을 바꾸거나 삭제하세요.`,
        );
      }
      const key = JSON.stringify([title, plan]);
      if (submission?.key !== key)
        submission = { key, id: crypto.randomUUID().replaceAll("-", "") };
      const request_id = submission.id;
      show(
        "실행 계획 검토",
        `<small>${esc(scope.selectedOptions[0].textContent)}</small>
        <h3>${esc(title)}</h3><p class="copy">${esc(plan.query)}</p>
        <ol>${plan.steps.map((s) => `<li>${stepNames[s]}</li>`).join("")}
        ${events.length ? `<li>일정 추가 승인 요청 ${events.length}건</li>` : ""}</ol>
        ${events.length ? `<ol>${events.map((w) => `<li>${eventSummary(w)}</li>`).join("")}</ol><p>실행 후 각 일정을 따로 승인하세요. 승인한 일정만 전송됩니다.</p>` : "<p>자료를 읽기만 합니다.</p>"}
        <p>${can("schedule") ? "등록하면 예약 실행 대상이 됩니다." : "예약 실행이 꺼져 있습니다. 등록 후 ‘지금 실행’을 눌러 주세요."} 재시도를 포함해 24시간 동안 최대 ${Math.min(state.limits.budget, Math.max(6, 3 + events.length))}단계까지 실행할 수 있습니다.</p>
        <div class="actions">${button("다시 편집", closeDialog)}
        ${button(
          "워크플로 등록",
          async () => {
            editor.inert = composer.inert = true;
            try {
              await api("submit", { request_id, title: title.trim(), ...plan });
              go("goals", "워크플로를 등록했습니다.");
            } finally {
              editor.inert = composer.inert = false;
            }
          },
          "primary",
        )}</div>`,
      );
    });
  });

  function renderSteps(focus) {
    const { steps } = draft;
    const controls = (step, i) => {
      const control = (label, offset) =>
        `<button type="button" data-index="${i}" data-offset="${offset}" aria-label="${stepNames[step]} ${label}">${label}</button>`;
      return i === 0
        ? "<small>필수</small>"
        : (i > 1 ? control("위로", -1) : "") +
            (i < steps.length - 1 ? control("아래로", 1) : "") +
            control("삭제", 0);
    };
    const panel = $("#steps");
    panel.innerHTML = `<h3>실행 순서</h3><ol>${steps.map((s, i) => `<li><div class="bar"><span tabindex="-1">${stepNames[s]}</span><div class="actions">${controls(s, i)}</div></div></li>`).join("")}</ol>
    <div class="actions">${["consolidate", "recommend"]
      .filter((s) => !steps.includes(s) && draft.available_steps.includes(s))
      .map(
        (s) =>
          `<button type="button" data-add="${s}">${icon("plus")}${stepNames[s]}</button>`,
      )
      .join("")}</div>`;
    updateBudget();
    panel.onclick = (e) => {
      const btn = e.target.closest("button");
      if (!btn || busy) return;
      const { add, index, offset } = btn.dataset;
      if (add) steps.push(add);
      else {
        const [removed] = steps.splice(Number(index), 1);
        if (Number(offset))
          steps.splice(Number(index) + Number(offset), 0, removed);
      }
      renderSteps(
        add
          ? steps.length - 1
          : Math.min(Number(index) + Number(offset), steps.length - 1),
      );
      announce("실행 순서 · " + steps.map((s) => stepNames[s]).join(", "));
    };
    if (focus !== undefined) panel.querySelectorAll("li span")[focus].focus();
  }
}
function workflowTiming(goal) {
  if (goal.state !== "pending") return "";
  if (!can("schedule")) return "<p>예약 실행이 꺼져 있어 직접 실행해야 합니다.</p>";
  return goal.next_attempt ? `<p>자동 재시도 · ${fmt(goal.next_attempt)} 이후</p>` : "";
}

async function goals() {
  if (!can("goals")) {
    $("#view").innerHTML = empty("워크플로를 만들거나 보려면 에이전트 목표 권한이 필요합니다.");
    return;
  }
  if (!$("#runs")) studio();
  const { items } = await api("goals");
  $("#runs").innerHTML =
    items
      .reverse()
      .map((g) => {
        async function run() {
          const r = await api("run", { id: g.id });
          if (r.results) {
            // Manual runs may never return this answer again.
            display(r);
            try {
              await goals();
            } catch (error) {
              if (error.name === "AbortError") throw error;
              if (["forbidden", "unauthorized"].includes(error.message)) {
                closeDialog();
                throw error;
              }
              announce("목표 목록을 새로고침하지 못했습니다. 연결을 확인하세요.");
            }
            return;
          }
          await goals();
          announce(
            statusNames[r.state] +
              (r.error
                ? " · 실행에 실패했습니다. 권한과 연결을 확인하세요."
                : ""),
          );
        }
        function display(r) {
          const reason = r.results.reason;
          const partial = Object.entries(r.results)
            .filter(([, v]) => v.truncated || v.next_after != null)
            .map(([key]) => stepNames[key]);
          const approval =
            (r.proposal_staged || g.proposal_staged) && can("read") && !team
              ? button("승인 요청 보기", () => go("pending"))
              : "";
          show(
            "실행 결과",
            `${partial.length ? "<p>일부 자료만 확인했습니다. 해당 단계 · " + partial.join(", ") + "</p>" : ""}${approval}<p class="copy">${esc(reason?.answer || "확인된 답변이 없습니다.")}</p>${evidence(reason?.evidence || [])}<details><summary>단계별 결과</summary>${pretty(r.results)}</details>`,
          );
        }
        function cancel() {
          show(
            "워크플로 취소",
            `<p>${esc(g.title)}의 다음 단계부터 실행을 중단합니다.</p>${button(
              "취소 확인",
              async () => {
                await api("cancel", { id: g.id });
                closeDialog();
                await goals();
                announce("워크플로를 취소했습니다.");
              },
              "primary",
            )}`,
          );
        }
        const history = g.history || [];
        const details = history.length
          ? `<details><summary>실행 이력 ${history.length}건</summary>
          <ol>${history.map((h) => `<li>${fmt(h.at)} · ${outcomes[h.outcome] || esc(h.outcome)} · 누적 ${h.spent}단계</li>`).join("")}</ol></details>`
          : "";
        return row(
          `<small>${statusNames[g.state]} · ${g.spent}/${g.budget}단계 사용</small><h3>${esc(g.title)}</h3>
          <p>${(g.steps || []).map((s) => stepNames[s]).join(" → ")}</p>
          <small>기한 ${fmt(g.expires)}${g.error ? " · " + (outcomes[g.error] || "실행 오류") : ""}</small>
          ${workflowTiming(g)}${details}`,
          (["pending", "running"].includes(g.state)
            ? button("취소", cancel)
            : "") +
            (g.state === "pending" && ["reason","index","graph","resolve","ask"].every(can) &&
              (g.steps ?? []).every((step) => step === "propose" || can(step))
              ? button(g.error ? "다시 실행" : "지금 실행", run, "primary")
              : "") +
            (g.has_result
              ? button("결과 보기", async () =>
                  display(await api("result", { id: g.id })),
                )
              : "") +
            (g.proposal_staged && can("read") && !team
              ? button("승인 요청 보기", () => go("pending"))
              : ""),
        );
      })
      .join("") || empty("등록한 워크플로가 없습니다.");
}
const features = {
  read: "자료 읽기",
  ask: "통합 검색",
  graph: "관계 그래프",
  index: "관계 색인",
  reason: "다단계 추론",
  resolve: "원문 열기",
  memory: "개인 메모 저장",
  local: "개인 일정 변경",
  goals: "에이전트 목표",
  learn: "관심사 학습",
  feedback: "선호도 반영",
  extract: "일정 추출",
  ai: "AI 모델 사용",
  get analyze() { return team ? "팀 자료 분석" : "일정 분석"; },
  audit: "활동 기록",
  admin: "조직 관리",
  consolidate: "지식 통합",
  schedule: "예약 실행",
  external: "외부 서비스 변경",
  recommend: "추천",
  notify: "알림",
  policy: "기능 권한",
  report: "일정 조회",
  pending: "승인 목록",
  decide: "승인 결정",
  propose: "일정 제안",
};
async function devices() {
  const panel = $("#devices");
  const { devices: items } = await api("devices");
  async function pair() {
    const { code, expires } = await api("pair_code");
    show(
      "기기 연결",
      `<p>연결할 기기에 아래 코드를 입력하세요. 다른 사람에게 공유하지 마세요.</p>
      <strong id="pair-code">${esc(code)}</strong><p>만료 시각 · ${fmt(expires)}</p>
      ${button("닫기", closeDialog)}`,
    );
  }
  const deviceLabel = d => d.name + " · 기기 번호 " + d.id.slice(0, 12);
  function revoke(device) {
    show(
      "기기 연결 해제",
      `<p>${esc(deviceLabel(device))} 기기가 더 이상 이 계정에 접근할 수 없습니다. 다음 연결 시 이 기기의 미전송 초안과 전송 대기 목록이 삭제됩니다. 연결을 해제할까요?</p>
      <div class="actions">${button("취소", closeDialog)}${button(
        "연결 해제",
        async () => {
          await api("revoke_device", { id: device.id });
          closeDialog();
          await devices();
          panel.querySelector("button").focus();
          announce("기기 연결을 해제했습니다.");
        },
        "primary",
      )}</div>`,
    );
  }
  panel.innerHTML = `<div class="bar"><h2>연결된 기기</h2><div class="actions">${button("새로 고침", devices)}${can("read") ? button("연결 코드 발급", pair) : ""}</div></div>
    <small>${can("read") ? "새 코드를 발급하면 이전 코드는 만료됩니다." : "새 기기를 연결하려면 자료 읽기 권한이 필요합니다."}</small>
    ${
      items
        .map((d) =>
          row(
            `<strong>${esc(deviceLabel(d))}</strong><p>${d.confirm_by ? "연결 확인 대기 · 만료 " + fmt(d.confirm_by) : "마지막 접속 · " + fmt(d.last_seen)}</p>`,
            button("연결 해제", () => revoke(d), "", "", "연결 해제 · " + deviceLabel(d)),
          ),
        )
        .join("") || empty("연결된 기기가 없습니다.")
    }`;
}

async function policy() {
  $("#view").innerHTML =
    `<p class="muted">${state.editable ? "이 작업 공간에서 내 계정이 사용할 기능을 정합니다. 관리자 제한은 변경할 수 없습니다." : "읽기 전용입니다. 운영 설정에서 workspace_preferences 경로를 지정하면 직접 제한할 수 있습니다."}</p>` +
    state.features
      .filter(
        (k) =>
          !team ||
          ![
            "memory",
            "local",
            "external",
            "notify",
            "extract",
          ].includes(k),
      )
      .map((k) => {
        const locked = state.locked.includes(k),
          denied = state.denied.includes(k),
          dep = !can(k) && !denied && !locked;
        return row(
          `<label for="f-${k}">${esc(features[k] || k)}</label>`,
          `<small>${locked ? "관리자 제한" : dep ? "관련 기능 꺼짐" : denied ? "꺼짐" : "켜짐"}</small><input type="checkbox" id="f-${k}" data-feature="${k}" ${can(k) ? "checked" : ""} ${!state.editable || locked || dep ? "disabled" : ""}>`,
        );
      })
      .join("");
  $("#view").onchange = (e) => {
    const el = e.target,
      feature = el.dataset.feature,
      enabled = el.checked;
    el.checked = !enabled;
    const applyChange = async () => {
      const change = await api("policy", {
        feature,
        enabled,
        revision: state.revision,
      });
      Object.assign(state, change);
      await policy();
      $("#f-" + feature).focus();
      announce(
        features[feature] +
          (enabled ? " 기능을 켰습니다." : " 기능을 껐습니다."),
      );
    };
    if (!enabled && can("goals") && ["goals", "read"].includes(feature)) {
      show(
        features[feature] + " 기능을 끌까요?",
        `<p>이 작업 공간의 목표 권한이 꺼집니다. 연결된 각 기기가 권한 변경을 확인하면 그 기기의 미전송 목표 초안과 전송 대기 목록이 삭제됩니다. 보관하려면 먼저 동기화하세요.</p>
        <div class="actions">${button("취소", closeDialog)}${button("권한 끄기", async () => {
          closeDialog();
          await applyChange();
        }, "primary")}</div>`,
      );
    } else {
      task(applyChange);
    }
  };
  if (!team) {
    $("#view").insertAdjacentHTML(
      "afterbegin",
      '<section id="devices"></section>',
    );
    await devices();
  }
}
let auditAfter = 0;
async function audit() {
  const { items } = await api("audit", { after: auditAfter });
  $("#tools").innerHTML =
    (auditAfter
      ? button("이전 기록", () => {
          auditAfter = Math.max(0, auditAfter - 100);
          go("audit");
        })
      : "") +
    (items.length === 100
      ? button("다음 기록", () => {
          auditAfter = items.at(-1).sequence;
          go("audit");
        })
      : "");
  $("#view").innerHTML =
    items
      .reverse()
      .map((r) =>
        row(
          `<strong>${esc(features[r.feature] || r.feature)}</strong><p class="muted">${fmt(Date.parse(r.at) / 1000)}</p>`,
          esc(
            { allowed: "허용", denied: "거부", failed: "실패" }[r.outcome] ||
              r.outcome,
          ),
        ),
      )
      .join("") || empty("기록된 활동이 없습니다.");
}

async function exportGraph(kind) {
  const { signal } = active;
  try {
    const handle = await window.showSaveFilePicker({
      suggestedName: `orbit-${kind}.ndjson`,
    });
    signal.throwIfAborted();
    announce("그래프 자료를 저장하고 있습니다…");
    const response = await fetch("/api", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ action: "export", team, kind }),
      signal,
    });
    if (!response.ok) throw new Error("export");
    // Keep a single incomplete line. Rejecting flush aborts the file before commit.
    let tail = "",
      end;
    const decoder = new TextDecoder("utf-8", { fatal: true });
    const validate = new TransformStream({
      transform(chunk, controller) {
        const lines = (tail + decoder.decode(chunk, { stream: true })).split(
          "\n",
        );
        tail = lines.pop();
        for (const line of lines) {
          if (end) throw new Error("unexpected record");
          const record = JSON.parse(line);
          if (record.type === "end") end = record;
        }
        controller.enqueue(chunk);
      },
      flush() {
        if (tail || decoder.decode() || !end) throw new Error("incomplete");
      },
    });
    const file = await handle.createWritable();
    await response.body.pipeThrough(validate).pipeTo(file, { signal });
    if (!signal.aborted)
      announce(
        end.source_truncated
          ? "파일을 저장했습니다. 원본 자료 중 일부만 포함되어 있습니다."
          : "그래프 자료를 저장했습니다.",
      );
  } catch (error) {
    if (!signal.aborted)
      announce(
        error.name === "AbortError"
          ? "저장을 취소했습니다."
          : "저장을 완료하지 못했습니다. 권한과 연결을 확인하고 다시 시도하세요.",
      );
  }
}
function exportOptions() {
  show(
    "그래프 내보내기",
    `<p>${esc(scope.selectedOptions[0].textContent)}의 자료를 NDJSON 파일로 저장합니다.</p>
    <form class="stack" id="export">
    <label>내보낼 자료<select name="kind">
      <option value="index">관계와 근거</option>
      <option value="interests">관심사별 가중치</option>
      <option value="consolidate">통합 지식과 근거</option>
    </select></label>
    <button class="primary">파일 저장</button></form>`,
  );
  form("#export", ({ kind }) => {
    closeDialog();
    return exportGraph(kind);
  });
}
async function graph() {
  if (window.showSaveFilePicker)
    $("#tools").innerHTML = button("내보내기", exportOptions);
  const view = $("#view");
  view.innerHTML = `<form id="nodes" class="search"><input type="search" aria-label="항목 이름" name="filter" placeholder="그래프에서 이름 찾기"><button>찾기</button></form><div id="map"></div>`;
  async function draw(filter = "", node = null, offset = 0, generation = null) {
    const map = $("#map");
    map.replaceChildren();
    let r;
    try {
      r = await api("neighborhood", { filter, node, offset, generation });
    } catch (error) {
      if (error.message !== "stale") throw error;
      map.innerHTML =
        empty("자료가 변경되었습니다. 최신 그래프에서 다시 확인하세요.") +
        button("처음부터 보기", () => draw(filter));
      return;
    }
    if (!r.node || !r.links) {
      map.innerHTML = empty(
        filter ? "일치하는 항목이 없습니다." : "표시할 관계가 없습니다.",
      );
      return;
    }
    const side = (field) =>
      [...new Set(r.edges.map((e) => e[field]).filter((n) => n !== r.node))]
        .map((n) => button(n, () => draw("", n)))
        .join("");
    const left = side("subject"),
      right = side("object");
    map.innerHTML = `<label>중심 항목 · 전체 ${r.count}개<select id="node">${[...new Set([r.node, ...r.names])].map((n) => `<option>${esc(n)}</option>`).join("")}</select></label>
 ${r.matches > 50 ? "<small>앞 50개만 표시합니다. 이름 검색으로 범위를 좁히세요.</small>" : ""}
 <div class="graph"><div class="stack">${left || "<span>연결 없음</span>"}</div>${left ? icon("next") : "<span></span>"}<strong style="text-align:center">${esc(r.node)}</strong>${right ? icon("next") : "<span></span>"}<div class="stack">${right || "<span>연결 없음</span>"}</div></div>
 <div class="bar"><h2>연결 근거 ${offset + 1}–${offset + r.edges.length} / ${r.links}</h2><div class="actions">${offset ? button("이전", () => draw(filter, r.node, offset - 16, r.generation)) : ""}${r.links > offset + 16 ? button("다음", () => draw(filter, r.node, offset + 16, r.generation)) : ""}</div></div>
 ${r.truncated ? "일부 자료만 표시합니다." : ""}${evidence(r.edges.map((e) => ({ ...e, quote: e.subject + " → " + e.predicate + " → " + e.object + "\n" + e.quote })))}`;
    $("#node").onchange = (e) => task(() => draw(filter, e.target.value));
  }
  form("#nodes", (v) => draw(v.filter.trim()));
  await draw();
}
async function admin() {
  const data = await api("admin");
  const view = $("#view");
  async function update(operation, v) {
    await api("admin", { operation, ...v, revision: data.revision });
    go("admin", "조직 설정을 저장했습니다.");
  }
  function confirmChange(label, operation, v) {
    const scope = operation === "active" ? "이 계정 전체" : "이 팀";
    const warning = v.value === false && ["member", "active"].includes(operation)
      ? `<p>연결된 기기가 변경을 확인하면 ${scope}의 미전송 초안과 전송 대기 목록이 삭제됩니다. 권한을 복구해도 삭제된 내용은 돌아오지 않습니다.</p>`
      : "";
    show(
      "변경 확인",
      `<p>${esc(label)}</p>${warning}${button("변경 적용", () => update(operation, v), "primary")}`,
    );
  }
  const users = Object.keys(data.users);
  const teams = Object.keys(data.teams);
  const options = (list) =>
    list.map((n) => `<option>${esc(n)}</option>`).join("");
  view.innerHTML = `<p class="muted">이 조직의 앱 접근을 관리합니다. 원본 자료의 공유 권한은 유지됩니다.</p>
 <form class="search" id="org"><input required maxlength="80" aria-label="조직 이름" name="value" value="${esc(data.organization)}"><button>이름 변경</button></form>
 <h2>사용자 · ${users.length}명</h2>${users
   .map((target) => {
     const u = data.users[target];
     return row(
       `<strong>${esc(target)}</strong> · ${u.admin ? "관리자" : "구성원"} · ${u.active ? "활성" : "중지"}`,
       target === state.person
         ? "내 계정"
         : ["admin", "active"]
             .map((k) => {
               const label =
                 k === "admin"
                   ? u.admin
                     ? "관리자 해제"
                     : "관리자 지정"
                   : u.active
                     ? "사용 중지"
                     : "사용 재개";
               return button(label, () =>
                 confirmChange(target + " · " + label, k, {
                   target,
                   value: !u[k],
                 }),
               );
             })
             .join(""),
     );
   })
   .join("")}
 <h2>팀과 자료 접근</h2><form class="search" id="create"><input name="group" required aria-label="새 팀 ID" placeholder="팀 ID · 영문, 숫자, 하이픈, 밑줄" maxlength="64"><button>팀 추가</button></form>
 <div class="access">${teams.length ? `<label>팀<select id="teamChoice">${options(teams)}</select></label><div id="members"></div>` : empty("등록한 팀이 없습니다.")}</div>`;
  form("#org", (v) => update("rename", v));
  form("#create", (v) => update("create", v));
  if (!teams.length) return;
  function members() {
    const group = $("#teamChoice").value,
      g = data.teams[group];
    $("#members").innerHTML = users
      .map((target) => {
        const member = g.members.includes(target),
          label = member ? "팀에서 제외" : "팀에 추가";
        const controls = member
          ? g.sources
              .map((source) => {
                const rule = g.deny[target]?.[source] || {},
                  docs = rule.documents || [];
                const change = (value, document) =>
                  confirmChange(
                    [
                      target,
                      group,
                      source,
                      document,
                      value ? "제한 해제" : "접근 제한",
                    ]
                      .filter(Boolean)
                      .join(" · "),
                    "access",
                    { group, target, source, document, value },
                  );
                return `<details><summary>${esc(source)} · ${rule.blocked ? "출처 차단" : "제한 문서 " + docs.length + "개"}</summary>
 ${button(rule.blocked ? "출처 제한 해제" : "출처 차단", () => change(!!rule.blocked))}
 ${docs
   .map((doc) =>
     row(
       esc(doc),
       button("제한 해제", () => change(true, doc)),
     ),
   )
   .join("")}
 <div class="search"><input aria-label="제한할 문서 ID" placeholder="근거에 표시된 문서 ID">${button(
   "문서 차단",
   (e) => {
     const input = e.currentTarget.previousElementSibling;
     if (input.value.trim()) change(false, input.value.trim());
     else input.focus();
   },
 )}</div></details>`;
              })
              .join("")
          : "";
        return (
          row(
            esc(target),
            button(label, () =>
              confirmChange(group + " · " + target + " · " + label, "member", {
                group,
                target,
                value: !member,
              }),
            ),
          ) + controls
        );
      })
      .join("");
  }
  $("#teamChoice").onchange = members;
  members();
}
let renderedApprovals = null;
let previous = null,
  timer;
async function watch(rev) {
  if (rev !== epoch) return;
  try {
    if (document.hidden) return;
    const observed = state.evidence_revision;
    const now = await api("activity");
    if (rev !== epoch || observed !== state.evidence_revision) return;
    if (
      JSON.stringify(state.enabled) !== JSON.stringify(now.permissions) ||
      now.revision !== state.directory_revision
    ) {
      go("search", "권한이나 조직 설정이 변경되었습니다.");
      return;
    }
    if (["search", "conversation"].includes(page) && now.evidence_revision !== state.evidence_revision) {
      state.evidence_revision = now.evidence_revision;
      if (dialog.open && !$("#note")) closeDialog();
      for (const selector of ["#results", "#tips", "#answers", "#history"])
        $(selector)?.replaceChildren();
      $("#live").textContent = page === "search"
        ? "자료가 변경되어 검색 결과를 지웠어요. 다시 검색해 주세요."
        : "자료가 변경되어 이전 답변을 닫았어요. 작성 중인 내용은 유지했어요.";
      previous = now;
      return;
    }
    if (page === "goals" && now.evidence_revision !== state.evidence_revision) {
      if (dialog.open) closeDialog();
      state.evidence_revision = now.evidence_revision;
      await goals();
    }
    if (page === "autonomy" && $("#research") && now.evidence_revision !== state.evidence_revision) {
      if (dialog.open) closeDialog();
      state.evidence_revision = now.evidence_revision;
      $("#researchDetail").replaceChildren();
      announce("자료가 변경되어 연구 결과를 닫았어요. 작성 중인 새 질문은 유지했어요.");
      previous = now;
      return;
    }
    if (now.evidence_revision !== state.evidence_revision &&
        ["graph", "team_insights", "autonomy"].includes(page)) {
      if (dialog.open) closeDialog();
      go("search", "자료가 변경되어 이전 결과를 닫았어요. 다시 검색해 주세요.");
      return;
    }
    if (previous && JSON.stringify(previous) !== JSON.stringify(now)) {
      const changed =
        JSON.stringify(previous.goals) !== JSON.stringify(now.goals);
      const researchChanged = JSON.stringify(previous.research) !== JSON.stringify(now.research);
      const approvalsChanged = now.approval_revision != null &&
        now.approval_revision !== previous.approval_revision;
      if (now.notify && researchChanged)
        $("#live").innerHTML = "자율 연구 상태가 변경되었습니다." +
          button("연구 보기", () => go("autonomy"));
      else if (now.notify && (changed || approvalsChanged))
        $("#live").innerHTML =
          (changed
            ? "워크플로 상태가 변경되었습니다."
            : "승인 요청이 변경되었습니다.") +
          button("확인", () =>
            changed && page === "goals"
              ? goals()
              : go(changed ? "goals" : "pending"),
          );
      if (!dialog.open && !busy && page === "goals" && changed) await goals();
    }
    if (page === "pending" && now.approval_revision != null && !busy && renderedApprovals !== now.approval_revision) {
      if (dialog.open) closeDialog();
      await pending();
    }
    previous = now;
  } catch (e) {
    if (rev === epoch && e.message === "forbidden") {
      reset();
      team = null;
      go("search", "현재 작업 공간에 접근할 수 없습니다.");
      return;
    }
    if (rev === epoch)
      $("#live").textContent = "상태 확인이 지연되고 있습니다.";
  } finally {
    if (rev === epoch) timer = setTimeout(() => watch(rev), 3000);
  }
}
async function start() {
  reset();
  const secret = location.hash.slice(1);
  history.replaceState(null, "", "/");
  try {
    if (secret && secret !== "failed") await post("/session", { secret });
    const info = await (await fetch("/providers")).json();
    if (info.authenticated) {
      await go("search");
      return;
    }
    document.body.classList.add("signedout");
    main.innerHTML = `<div id="signin"><h1>Intelligence Orbit 로그인</h1><p>${secret === "failed" ? "로그인을 완료하지 못했습니다. 등록된 계정과 동의 여부를 확인하세요." : info.providers.length ? "조직에 등록된 계정으로 로그인하세요." : "서버 터미널에 표시된 일회용 연결 주소를 여세요."}</p>${info.providers
      .map((p) =>
        button(
          p === "entra"
            ? "Microsoft Entra ID로 로그인"
            : "Google Workspace로 로그인",
          async () => {
            const r = await post("/login", { provider: p });
            location.assign(r.url);
          },
          p === "entra" ? "primary" : "",
        ),
      )
      .join("")}</div>`;
  } catch {
    notice.textContent =
      "연결 주소를 사용할 수 없습니다. 터미널에서 새 주소를 열어 주세요.";
  }
}
start();
