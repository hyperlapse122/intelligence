"use strict";
async function team_insights() {
  const view = $("#view");
  if (!team) {
    view.innerHTML = empty("먼저 팀을 선택하세요.");
    return;
  }
  const allowed = [
    "read",
    "ai",
    "analyze",
    "ask",
    "index",
    "graph",
    "resolve",
    "reason",
  ].every(can);
  const reports = {
    map: "팀 관계도",
    pre: "회의 준비",
    post: "회의 결과",
    onboarding: "온보딩",
    decisions: "결정 내역",
    risks: "위험과 의존 관계",
    policy: "내 권한",
    audit: "내 활동 기록",
  };
  const kinds = {
    expertise: "담당자",
    relationship: "관계",
    source: "자료",
    agenda: "안건",
    decision: "결정",
    action: "할 일",
    summary: "요약",
    risk: "위험",
    dependency: "의존 관계",
    guide: "안내",
  };
  view.innerHTML = `<form id="report" class="stack"><label>보고서<select name="op">${Object.entries(
    reports,
  )
    .filter(([op]) =>
      op === "audit" ? state.admin && can("audit") : op === "policy" || allowed,
    )
    .map(([op, label]) => `<option value="${op}">${label}</option>`)
    .join("")}</select></label>
 <label id="filterQuery">문서 제목 또는 본문 검색 (선택)<input name="query" type="search" maxlength="512"></label><button class="primary">조회</button></form>
 ${allowed ? "" : empty("팀 자료를 분석하려면 아래 권한을 확인하세요.")}<section id="reportResult"></section>`;
  const select = $("#report").elements.op;
  function sync() {
    const hide = ["policy", "audit"].includes(select.value);
    $("#filterQuery").hidden = hide;
    $("#report").elements.query.disabled = hide;
  }
  select.onchange = sync;
  sync();
  async function load(fields) {
    const { op, items } = await api("team_insights", fields);
    function render(item) {
      if (op === "policy")
        return row(
          esc(features[item.title] || item.title),
          item.text === "Allowed" ? "허용" : "차단",
        );
      if (op === "audit")
        return row(
          esc(reports[item.title.split(".").at(-1)] || item.title),
          esc(
            item.text.replace(
              / · (allowed|denied|failed)$/,
              (_, key) =>
                " · " +
                { allowed: "허용", denied: "거부", failed: "실패" }[key],
            ),
          ),
        );
      const title = item.title.replace(
        / · No contact found for this dependency$/,
        " · 열람 가능한 자료에서 담당자를 찾지 못했습니다",
      );
      return `<article><h3>${kinds[item.kind]} · ${esc(title)}</h3>${evidence([{ citation: item.citation, quote: item.text }])}</article>`;
    }
    $("#reportResult").innerHTML =
      `<h2>${reports[op]}${fields.query ? " · " + esc(fields.query) : ""}</h2>${items.map(render).join("") || empty("표시할 항목이 없습니다.")}${op === "audit" && items.length === 100 ? button("다음 기록", () => load({ op, after: items.at(-1).sequence })) : ""}`;
    announce(reports[op] + " " + items.length + "건을 불러왔습니다.");
  }
  form("#report", load);
  await load({ op: select.value });
}
