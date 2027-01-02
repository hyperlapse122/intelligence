"use strict";
async function personal_insights() {
  const view = $("#view");
  if (team || !can("read") || !can("local")) {
    view.innerHTML = empty(
      "개인 작업 공간에서 자료 읽기와 개인 일정 변경 권한을 확인하세요.",
    );
    return;
  }
  const kinds = {
    habit: "습관",
    habit_log: "습관 실천",
    health: "건강",
    exercise: "운동",
    expense: "지출",
    subscription: "정기 결제",
    trip: "여행",
    contact: "연락처",
    goal: "목표",
  };
  const fields = {
    habit: ["name"],
    habit_log: ["habit_id", "date"],
    health: ["date", "metric", "value", "unit"],
    exercise: ["date", "activity", "minutes"],
    expense: ["date", "name", "amount", "currency"],
    subscription: ["name", "amount", "currency", "cadence", "next_date"],
    trip: ["location", "zone", "start_date", "end_date"],
    contact: ["name", "relationship", "email", "phone", "birthday"],
    goal: ["name", "action", "target_date"],
  };
  const labels = {
    name: "이름",
    habit_id: "습관",
    date: "날짜",
    metric: "측정 항목",
    value: "측정값",
    unit: "단위",
    activity: "운동 종류",
    minutes: "시간 (분)",
    amount: "금액",
    currency: "통화 코드",
    cadence: "결제 주기",
    next_date: "다음 결제일",
    location: "여행지",
    zone: "시간대 (예시 Asia/Seoul)",
    start_date: "출발일",
    end_date: "도착일",
    relationship: "관계",
    email: "이메일",
    phone: "전화번호",
    birthday: "생일",
    action: "일정 제목",
    target_date: "목표일",
  };
  const periods = { weekly: "매주", monthly: "매월", yearly: "매년" };
  const request = (op, data = {}) => api("personal_insights", { op, ...data });
  const options = (entries, value) =>
    entries
      .map(
        ([key, label]) =>
          `<option value="${esc(key)}" ${key === value ? "selected" : ""}>${esc(label)}</option>`,
      )
      .join("");
  let operation;
  let { items, generations = {} } = await request("list");
  const records = (kind) => items.filter((x) => x.kind === kind);
  function describe(item) {
    return fields[item.kind]
      .filter((k) => item[k] != null)
      .map((k) => {
        if (k === "date" && item.measured_at) return item.measured_at;
        const v = item[k];
        if (k === "habit_id")
          return records("habit").find((x) => x.id === v)?.name || v;
        if (k === "cadence") return periods[v];
        if (k === "minutes") return v + "분";
        return v;
      })
      .join(" · ");
  }
  function field(k, value) {
    const optional = ["email", "phone", "birthday", "target_date"].includes(k);
    const attributes = {
      minutes: 'type="number" min="1" max="1440"',
      value: 'type="number" step="any" min="-1e15" max="1e15"',
      amount:
        'inputmode="decimal" pattern="[0-9]{1,12}([.][0-9]{1,6})?" title="소수점 아래 여섯 자리까지 입력하세요."',
      currency: 'pattern="[A-Z]{3}" title="영문 대문자 세 글자를 입력하세요."',
      phone: 'type="tel"',
      email: 'type="text" inputmode="email" autocapitalize="none"',
    };
    const choices =
      k === "habit_id"
        ? records("habit").map((x) => [x.id, x.name])
        : k === "cadence"
          ? Object.entries(periods)
          : null;
    const attr =
      k.endsWith("date") || k === "birthday"
        ? 'type="date"'
        : attributes[k] || 'type="text"';
    const input = choices
      ? `<select required name="${k}">${options(choices, value)}</select>`
      : `<input name="${k}" ${attr} maxlength="512" value="${esc(value ?? (k === "currency" ? "KRW" : ""))}" ${optional ? "" : "required"}>`;
    return `<label>${labels[k]}${optional ? " (선택)" : ""}${input}</label>`;
  }
  function edit(kind, item = {}) {
    if (kind === "habit_log" && !records("habit").length) {
      announce("실천 내역을 남기려면 먼저 습관을 추가하세요.");
      return;
    }
    show(
      kinds[kind] + (item.id ? " 수정" : " 추가"),
      `<form class="stack" id="recordEdit">${fields[kind].map((k) => field(k, item[k])).join("")}<button class="primary">저장</button></form>`,
    );
    const id = item.id || crypto.randomUUID();
    const generation = generations[`${kind}:${id}`] ?? 0;
    form("#recordEdit", async (values) => {
      const record = { kind, id };
      for (const [k, v] of Object.entries(values))
        if (v.trim())
          record[k] = ["minutes", "value"].includes(k) ? Number(v) : v.trim();
      if (item.measured_at && record.date === item.date) record.measured_at = item.measured_at;
      const editor = $("#recordEdit");
      editor.inert = true;
      try {
        await request("save", { record, generation, expected: item.id ? item : null });
      } finally {
        editor.inert = false;
      }
      await refresh(kind, "기록을 저장했습니다.");
    });
  }
  async function refresh(kind, message) {
    closeDialog();
    ({ items, generations = {} } = await request("list"));
    const plan = $("#planGoal");
    const draft = plan && new FormData(plan);
    render(kind);
    if (draft && $("#planGoal")) {
      const controls = $("#planGoal").elements;
      for (const [key, value] of draft) controls[key].value = value;
      if (!controls.goal_id.value) {
        operation = undefined;
        message += " 기존 목표가 없어 다른 목표를 선택해 주세요.";
      }
    } else operation = undefined;
    $("#recordKind").focus();
    announce(message);
  }
  function remove(item) {
    const { kind, id } = item;
    const generation = generations[`${kind}:${id}`] ?? 0;
    show(
      kinds[kind] + " 기록을 삭제할까요?",
      `<p>${esc(describe(item))}</p>${kind === "habit" ? "<p>실천 기록이 있으면 먼저 삭제하세요.</p>" : kind === "goal" ? "<p>일정에 연결된 목표는 삭제할 수 없습니다.</p>" : ""}${button(
        "삭제",
        async () => {
          const result = await request("delete", { kind, id, expected: item, generation });
          await refresh(kind, result.restored ? "다른 기기에서 복원한 기록을 유지했습니다." : "기록을 삭제했습니다.");
        },
      )}`,
    );
  }
  const planText = (p) =>
    [
      p.date,
      p.time,
      p.minutes + "분",
      p.change.Create.title,
      p.location,
      p.zone,
    ]
      .filter(Boolean)
      .join(" · ");
  async function summary({ date }) {
    const s = await request("summary", date ? { date } : {});
    const group = (label, data) =>
      `<h3>${label}</h3>${data.map((x) => row(esc(x))).join("") || empty("기록이 없습니다.")}`;
    $("#daily").innerHTML =
      `<h2>${esc(s.date)} · ${esc(s.zone)}</h2>` +
      group(
        "습관",
        s.habits.map(
          (h) =>
            `${h.name} · ${h.completed_today ? "완료" : "미완료"} · 연속 ${h.streak}일 · 최근 7일 중 ${h.completed_last_7_days}일`,
        ),
      ) +
      group("최근 측정값", s.health.map(describe)) +
      group(
        "최근 7일 운동 · " + s.exercise.minutes + "분",
        s.exercise.sessions.map(describe),
      ) +
      group(
        "이번 달 지출",
        Object.entries(s.spending).map(([c, a]) => a + " " + c),
      ) +
      group(
        "30일 내 정기 결제",
        s.subscriptions.map((x) =>
          [x.renewal_date, x.name, x.amount, x.currency].join(" · "),
        ),
      ) +
      group("여행", s.travel ? [describe(s.travel)] : []) +
      group("목표", s.goals.map(describe)) +
      group("일정 제안", s.plans.map(planText)) +
      group("연락처", s.contacts.map(describe));
    announce(s.date + " 요약을 불러왔습니다.");
  }
  function render(kind) {
    const goals = records("goal");
    view.innerHTML = `<div class="bar"><label>기록 종류<select id="recordKind">${options(Object.entries(kinds), kind)}</select></label>${button("기록 추가", () => edit($("#recordKind").value), "primary", "plus")}</div>
 <section id="entries"></section>
 <details><summary>건강·운동 기록 가져오기</summary><form id="importHealth" class="stack"><label>건강·운동 기록 파일 (CSV, JSON, FHIR JSON)<input type="file" name="file" accept=".csv,.json,text/csv,application/json,application/fhir+json" required></label><small>한 번에 1~500건을 가져올 수 있습니다.</small><button>미리 보기</button></form></details>
 <h2>목표를 일정으로 제안</h2>
 ${goals.length ? `<form class="stack" id="planGoal"><label>목표<select required name="goal_id">${options(goals.map((x) => [x.id, x.name + " · " + x.action]))}</select></label>${field("date")}<label>시작 시각<input type="time" name="time" required></label>${field("minutes", 30)}<small>여행 중에는 여행지 시간대를 적용합니다. 승인하면 내 일정에 추가됩니다.</small><button>승인 요청</button></form><p id="proposed" role="status"></p>` : empty("목표를 추가하면 일정을 제안할 수 있습니다.")}
 ${can("analyze") ? '<form class="bar" id="summaryDate"><label>요약 기준일 (기본값은 오늘)<input type="date" name="date"></label><button>하루 요약 보기</button></form><section id="daily"></section>' : empty("하루 요약에는 일정 분석 권한이 필요합니다.")}`;
    function entries(k) {
      $("#entries").innerHTML =
        records(k)
          .map((x) =>
            row(
              esc(describe(x)),
              button("수정", () => edit(k, x), "", "", "수정 · " + describe(x)) +
                button("삭제", () => remove(x), "", "", "삭제 · " + describe(x)),
            ),
          )
          .join("") || empty(kinds[k] + " 기록이 없습니다.");
    }
    entries(kind);
    $("#recordKind").onchange = (e) => {
      entries(e.target.value);
    };
    if (goals.length) {
      $("#planGoal").oninput = () => { operation = undefined; };
      form("#planGoal", async (v) => {
        const p = await request("plan", { ...v, minutes: Number(v.minutes), operation: operation ??= crypto.randomUUID() });
        operation = undefined;
        $("#proposed").textContent = p.pending ? "승인 요청에서 확인하세요. " + planText(p) : "이미 처리한 요청입니다. 다시 제안하려면 일정을 확인해 주세요.";
        $("#daily")?.replaceChildren();
      });
    }
    if (can("analyze")) form("#summaryDate", summary);
    form("#importHealth", async ({ file }) => {
      const rev = epoch;
      let text;
      try {
        text = await file.text();
      } catch {
        if (rev === epoch) announce("파일을 읽을 수 없습니다. 다시 선택하세요.");
        return;
      }
      if (rev !== epoch) return;
      let records, version, existing;
      try {
        ({ items: records, version, existing } = await request("preview_health", { text }));
      } catch (error) {
        if (error.message !== "invalid_request") throw error;
        announce("저장한 기록이 없습니다. 파일 형식과 값, 중복 ID를 확인하세요.");
        return;
      }
      const preview = records.map((record, index) => {
        const action = record.legacy_id ? "출처 확인" : existing[index] ? "덮어쓰기" : "추가";
        return `<li>${action} · ${esc(describe(record))}</li>`;
      });
      const save = async (keepSeparate) => {
        const saved = await request("import_health", { records, version, keep_separate: keepSeparate });
        await refresh(saved.items[0].kind, saved.items.length + "건을 가져왔습니다.");
      };
      const match = records.some((record) => record.legacy_id);
      show(
        "건강·운동 기록 " + records.length + "건을 가져올까요?",
        `<p>종류와 ID가 같은 기존 기록을 덮어씁니다.</p><ul>${preview.join("")}</ul>` +
          (match
            ? "<p>출처 확인 항목은 출처가 없는 이전 기록과 ID 및 측정값이 일치합니다. 모두 같은 출처라면 기존 기록에 연결하세요. 별도로 저장하면 두 기록이 모두 남습니다.</p>" +
              button("기존 기록에 출처 연결 후 저장", () => save(false)) +
              button("별도 기록으로 저장", () => save(true))
            : button("가져오기", () => save(false))),
      );
    });
  }
  render("habit");
}
