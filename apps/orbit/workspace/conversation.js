"use strict";

async function conversation() {
  const rev = epoch;
  const ask = ["ask","read","graph","index","resolve"].every(can);
  const capture = !team && can("memory") && can("read");
  $("#view").innerHTML = `
    ${ask ? `<form id="chat" class="stack">
      <label>자료에 대해 질문하기<input name="query" required maxlength="4096" pattern=".*\\S.*"></label>
      <button class="primary">질문 보내기</button>
    </form><div id="answers" aria-live="polite"></div>` : empty("대화에는 읽기, 검색, 그래프, 색인과 원문 조회 권한이 필요합니다.")}
    ${capture ? `<h2>개인 자료 추가</h2>
    <form id="capture" class="stack">
      <label>파일, 사진 또는 오디오 (최대 640 KiB)<input type="file" name="file" required></label>
      <div class="actions">
        ${button("사진 찍기", () => pick("image/*", "environment"))}
        ${button("녹음하기", () => pick("audio/*", "user"))}
      </div>
      <label>검색용 설명 (최대 2,048자, 검색할 텍스트가 없으면 필수)<textarea name="description"></textarea></label>
      <button>개인 자료에 저장</button>
    </form>` : ""}
    <h2>활동 및 알림</h2>
    ${button("활동 새로고침", refresh)}
    <div id="activity" role="status"></div>
    ${ask ? '<h2>이전 대화</h2><div id="history"></div>' : ""}`;

  function turn({ query, text, sources = [] }) {
    return row(`<h3 class="copy">${esc(query)}</h3><p class="copy">${esc(text)}</p>
      ${sources.length ? `<details><summary>출처 ${sources.length}개</summary>
        ${sources.map((s) => `<h3>${esc(s.title)}</h3><small>${esc(s.source)}</small><p class="copy">${esc(s.text)}</p>`).join("")}
      </details>` : ""}`);
  }

  async function refresh() {
    const { notify, approvals, pending_incomplete, goals } = await api("activity");
    const runs = Object.entries(goals);
    $("#activity").innerHTML =
      row(notify ? "알림 켜짐" : "알림 꺼짐", button("기능 권한", () => go("policy"))) +
      (approvals == null ? "" : row(`승인 대기 ${approvals}건`, button("승인 목록", () => go("pending")))) +
      (pending_incomplete ? row("일부 출처를 확인할 수 없어 확인된 승인 요청만 표시합니다.") : "") +
      (can("goals") ? row(`워크플로 ${runs.length}개`, button("워크플로 보기", () => go("goals"))) : "") +
      runs.map(([id, [status]]) => row(esc(id), esc(statusNames[status] || status))).join("");
  }

  if (ask) {
    const input = $("#chat").elements.query;
    form("#chat", async ({ query }) => {
      input.readOnly = true;
      try {
        const reply = await api("chat", { query: query.trim() });
        $("#answers").insertAdjacentHTML("afterbegin", turn({ ...reply, query }));
        input.value = "";
        if (input.form.contains(document.activeElement)) input.focus();
      } finally {
        input.readOnly = false;
      }
    });
  }

  function pick(accept, mode) {
    const picker = document.createElement("input");
    picker.type = "file";
    picker.accept = accept;
    if (mode) picker.setAttribute("capture", mode);
    picker.onchange = () => {
      if (!picker.files.length || rev !== epoch) return;
      const file = $("#capture").elements.file;
      file.files = picker.files;
      file.dispatchEvent(new Event("change"));
    };
    picker.click();
  }

  if (capture) {
    const upload = $("#capture");
    const { file, description } = upload.elements;
    let requestId, blankFile;
    function changed() {
      requestId = null;
      const selected = file.files[0];
      file.setCustomValidity(
        selected?.size > 640 * 1024 ? "640 KiB 이하의 파일을 선택하세요." :
        selected?.size === 0 ? "내용이 있는 파일을 선택하세요." : "",
      );
      description.required = !!selected && (selected === blankFile || !selected.type.startsWith("text/"));
      description.setCustomValidity(
        [...description.value.trim()].length > 2048 ? "설명을 2,048자 이내로 줄여 주세요." :
        description.required && !description.value.trim() ? "검색에 사용할 설명을 입력하세요." : "",
      );
    }
    file.onchange = () => { blankFile = null; changed(); };
    description.oninput = changed;
    form("#capture", async ({ file, description }) => {
      requestId ??= Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) =>
        byte.toString(16).padStart(2, "0"),
      ).join("");
      const id = requestId;
      const bytes = new Uint8Array(await file.arrayBuffer());
      if (rev !== epoch || id !== requestId) return;
      if (!description.trim() && (!file.type.startsWith("text/") ||
          !Array.from(new TextDecoder().decode(bytes.slice(0, 8192))).slice(0, 2048).join("").trim())) {
        blankFile = file;
        changed();
        upload.elements.description.reportValidity();
        return;
      }
      let binary = "";
      for (let i = 0; i < bytes.length; i += 8192)
        binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
      await api("capture", {
        name: file.name,
        mime: file.type || "application/octet-stream",
        data: btoa(binary),
        description: description.trim(),
        request_id: id,
      });
      if (id === requestId) {
        blankFile = null;
        upload.reset();
        changed();
      }
      announce(`${file.name} 파일을 개인 자료에 저장했습니다.`);
    });
  }

  // The workspace serializes actions. Don't offer submissions until
  // both startup requests finish, including the error path.
  const forms = [ask && $("#chat"), capture && $("#capture")].filter(Boolean);
  for (const form of forms) form.inert = true;
  try {
    const results = await Promise.allSettled([
      refresh(),
      ask && api("chat_history").then(({ items }) => {
        $("#history").innerHTML = items.slice().reverse().map(turn).join("") || empty("이전 대화가 없습니다.");
      }),
    ]);
    const failed = results.find(result => result.status === "rejected");
    if (failed) throw failed.reason;
  } finally {
    for (const form of forms) form.inert = false;
  }
}
