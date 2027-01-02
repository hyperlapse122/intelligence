"use strict";
async function autonomy() {
  const view = $("#view");
  if (!can("goals")) {
    view.innerHTML = empty(
      "연구 목표를 관리하려면 에이전트 목표 권한이 필요합니다.",
    );
    return;
  }
  const names = {
    ...statusNames,
    ready: "실행 가능",
    paused: "일시 정지",
    failed: "실패",
  };
  const agents = {
    planner: "계획",
    researcher: "조사",
    reviewer: "검토",
    advisor: "추천",
  };
  const ceiling = Math.min(100, state.limits.budget);
  const { goals } = await api("autonomy", { op: "list" });
  view.innerHTML = `<details ${goals.length ? "" : "open"} id="newGoal"><summary>연구 목표 만들기</summary>
 <form id="research" class="stack"><label>조사할 질문<textarea name="query" maxlength="1024" required></textarea></label>
 <label>예산 (단위)<input name="budget" type="number" min="1" max="${ceiling}" value="${Math.min(16, ceiling)}" required></label>
 <label>기간 (일)<input name="horizon_days" type="number" min="1" max="365" value="30" required></label>
 <small>실행을 시도할 때마다 예산을 사용합니다. 모델을 사용하면 질문과 의견이 설정된 서비스로 전송됩니다.</small>
 <button class="primary">목표 만들기</button></form></details><div id="researchList"></div><section id="researchDetail"></section>`;
  function result({ agent, result: r }) {
    if (!r) return "";
    if (agent === "planner")
      return `<ol>${r.map((q) => `<li>${esc(q)}</li>`).join("")}</ol>`;
    if (agent === "advisor")
      return evidence(r.suggestions) || empty("추천 자료가 없습니다.");
    if (agent === "reviewer")
      return (
        r.memories
          .map(
            (m) =>
              `<p>${esc([m.subject, m.predicate, m.object].join(" → "))} · 출처 ${m.sources.length}개</p>${evidence(m.evidence.map((i) => r.evidence[i]))}`,
          )
          .join("") || empty("통합할 근거가 없습니다.")
      );
    return `<p class="copy">${esc(r.answer)}</p>${r.conflicts.length ? "<p>서로 다른 출처의 내용이 일치하지 않습니다.</p>" : ""}${evidence(r.evidence) || empty("근거를 찾지 못했습니다.")}`;
  }
  function list() {
    $("#researchList").innerHTML =
      goals
        .map((g) =>
          row(
            `<strong>${esc(g.query)}</strong><br><small>${names[g.status]} · 예산 ${g.spent}/${g.budget}</small>`,
            button("상세 보기", async () =>
              display(await api("autonomy", { op: "get", id: g.id })),
            ),
          ),
        )
        .join("") || empty("질문과 예산을 입력해 첫 연구를 시작하세요.");
  }
  function updateList(g) {
    const index = goals.findIndex((x) => x.id === g.id);
    if (index < 0) goals.unshift(g);
    else goals[index] = g;
    list();
  }
  const feedbackDrafts = new Map();
  function display(g) {
    updateList(g);
    const change = async (op, fields = {}) => {
      const args = { op, id: g.id, ...fields };
      if (op !== "get") args.expected = [g.revision, g.spent, g.status];
      const next = await api("autonomy", args);
      if (op === "cancel" || (op === "feedback" && feedbackDrafts.get(g.id) === fields.text))
        feedbackDrafts.delete(g.id);
      display(next);
      announce("현재 상태 · " + names[next.status]);
    };
    const control = (op, label) => button(label, () => change(op));
    const revise = g.can_revise ?? (
      !["expired", "cancelled", "exhausted"].includes(g.status) &&
      g.spent < g.budget && Date.now() < g.deadline * 1000
    );
    const staleNotice = revise
      ? "출처가 변경되어 이전 결과를 숨겼습니다. 계획을 다시 세워 새 결과를 확인하세요."
      : "출처가 변경되어 이전 결과를 숨겼습니다.";
    $("#researchDetail").innerHTML = `<h2 tabindex="-1">${esc(g.query)}</h2>
 <p>${names[g.status]} · 남은 예산 ${g.budget - g.spent}단위 · 마감 ${esc(new Date(g.deadline * 1000).toLocaleString("ko-KR"))}</p>
 ${g.stale ? `<p>${staleNotice}</p>` : ""}
 <div class="actions">${control("get", "새로 고침")}${g.status === "ready" && !g.stale ? control("run", "한 단계 실행") : ""}${["running", "ready"].includes(g.status) ? control("pause", "일시 정지") : g.status === "paused" && !g.stale ? control("resume", "재개") : ""}
 ${
   g.status === "cancelled"
     ? ""
     : button("목표 취소", () =>
         show(
           "연구 목표를 취소할까요?",
           `<p>${esc(g.query)}</p><p>단계와 결과, 의견, 추천이 모두 삭제됩니다.</p>${button(
             "취소 확정",
             async () => {
               await change("cancel");
               closeDialog();
             },
           )}`,
         ),
       )
 }</div>
 ${g.recommendations.length ? "<h3>추천</h3>" + g.recommendations.map((t) => row(esc(t.replace(/^Compare the conflicting sources for /, "상충하는 출처 비교 · ").replace(/^Add a source for /, "출처 추가 · ")))).join("") : ""}
 ${g.steps.map((s, i) => `<details ${s.status === "completed" ? "open" : ""}><summary>${i + 1}. ${agents[s.agent]} · ${names[s.status]} · ${s.cost}단위</summary><p>${esc(s.query)} · ${s.attempts}회 시도 ${esc(s.model)}</p>${result(s)}</details>`).join("")}
 ${g.feedback.map((t) => row("의견 · " + esc(t))).join("")}
 ${revise ? `<details><summary>계획 다시 세우기</summary><p>이전 단계와 결과를 지우고 실행 가능한 상태로 돌아갑니다. 남은 예산과 마감일은 유지됩니다.</p>${control("replan", "기존 의견으로 다시 계획")}${can("feedback") ? '<form id="revise" class="stack"><label>새 의견<textarea name="text" required maxlength="512"></textarea></label><button>의견 반영 후 다시 계획</button></form>' : ""}</details>` : ""}`;
    if ($("#revise")) {
      const input = $("#revise textarea");
      input.value = feedbackDrafts.get(g.id) ?? "";
      input.oninput = () => feedbackDrafts.set(g.id, input.value);
      form("#revise", (v) => change("feedback", v));
    }
    $("#researchDetail h2").focus();
  }
  let requestId;
  $("#research").oninput = () => { requestId = undefined; };
  form("#research", async (v) => {
    const submitted = requestId ??= crypto.randomUUID();
    const g = await api("autonomy", {
      op: "create",
      request_id: submitted,
      query: v.query,
      budget: Number(v.budget),
      horizon_days: Number(v.horizon_days),
    });
    if (requestId === submitted) {
      requestId = undefined;
      $("#research").reset();
      $("#newGoal").open = false;
      display(g);
    } else {
      updateList(g);
      announce("연구 목표를 만들었어요. 새로 입력한 내용은 유지했어요.");
    }
  });
  list();
}
