# Intelligence Orbit workspace

[Organization mode with Entra ID and Google Workspace sign-in](organization.md)

The interface is in Korean. This guide gives each label in Korean with its meaning in English.

## Personal mode

Use one account on a personal computer to manage knowledge search, the relationship graph, the calendar, approvals, goals and permissions. It uses the existing [personal service settings](life.md) and [installation steps](../../deploy/sources/installation.md). Use the same configuration file and environment variables as the service that runs scheduled work.

## Run

If the installation path is /srv/brain and the account is ada, run this command.

```sh
/srv/brain/venv/bin/python -B /srv/brain/deploy/sources/workspace.py /srv/brain/ada/life.json
```

Open the address printed in the terminal in a browser on the same computer. The address works only once. Do not share it or leave the output in a shared log. After you sign out, a new address appears in the terminal. Press Ctrl+C in the terminal to stop the server. If you lose the browser session, restart the server.

The default address is port 8765 on 127.0.0.1. Do not use it for public access or for hosting several users. Only the server reads the tokens and storage keys of the personal service. After you change account settings or team membership, restart the server. A change to the policy file does not need a restart.

## Optional settings

You can add these entries at the top level of life.json.

```json
{
  "workspace_port": 8765,
  "workspace_preferences": "/srv/brain/ada/workspace-preferences.json"
}
```

Set a new path that the service user can write to, in a directory used only by that account. Do not share the path with the central policy or another file. The file stores only account and team identifiers and the features the user turned off. If you omit the path, permissions are read-only. A user cannot turn on a feature that an administrator restricted. The audit log of permission changes records an allowed request before the settings file is replaced. If a disk error occurs, reopen the permissions screen to check whether the change applied.

## Everyday use

- Choose your personal space or one of your teams in the **작업 공간** (workspace) selector. Switching clears the search text and results. Work already submitted to the server may continue.
- Find documents and check the source in **지식 검색** (knowledge search). **관계 따라 찾기** (follow relationships) explores paths through names extracted from the documents. Select a connected item in the graph to move the center to it. If AI is configured, permitted documents and your question may go to that model.
- In **내 일정** (my calendar), leave the end time empty to create a to-do. Review added events, completed to-dos and canceled events in **승인 요청** (approval requests). After approval, a separate scheduled worker sends changes to outside services.
- Register a goal in **에이전트 목표** (agent goals) and select **지금 실행** (run now) to see the result. Select **새로 고침** (refresh) to update the status. Scheduled runs need a [timer](../../deploy/sources/installation.md). Open the saved answer of a completed goal with **결과 보기** (view result).
- **활동 기록** (activity log) lists 100 entries at a time for the selected scope. An allowed entry means that the action was permitted. Check the service's own delivery record for the actual result.

## Workflow Studio

Choose your personal space or a team and open **워크플로 스튜디오** (Workflow Studio). Enter a request such as “Atlas의 담당자를 정리하고 관련 자료를 추천해 줘” (list the owners of Atlas and recommend related material). In the draft, move the steps yourself or ask for a change, such as “추천 단계를 빼 줘” (remove the recommendation step).

If your personal calendar is connected, enter “내일 오후 3시부터 4시까지 기획 회의 일정 추가해 줘” (add a planning meeting tomorrow from 3 to 4 p.m.). Then revise it with “오후 5시부터 6시까지로 바꿔 줘” (change it to 5 to 6 p.m.). Check the target and the time zone on the review screen, then register it. You can propose up to 21 at once. In a team you can only look up information.

To propose several events, separate them with commas or line breaks, such as “내일 오후 3시부터 4시까지 기획 회의, 모레 15:00~16:00 독서 일정 추가해 줘” (add a planning meeting tomorrow from 3 to 4 p.m. and reading the day after from 15:00 to 16:00). If a date or time is unclear, follow the prompt and enter all the events again. In the draft, you can edit or delete each event, or select **일정 하나 더 추가** (add another event) to enter a new one.

Check every event in **실행 계획 검토** (review the run plan), then select **워크플로 등록** (register workflow). When the run ends, approve or reject each event separately in **승인 요청**. Only approved events go to the outside calendar. Open the answers and evidence saved by automatic runs with **결과 보기** in **실행 기록** (run history).

## Connect a personal device

In your personal space, open **기능 권한** (feature permissions) and select **연결 코드 발급** (issue a connection code). Enter the code on the device within 5 minutes. Do not share the code. A new code invalidates the previous one. Select **새로 고침** to see the connected devices, and select **연결 해제** (disconnect) for a device you no longer use.

## Export the graph

**그래프 내보내기** (export graph) appears when the browser can ask where to save a file. If the export holds only part of the source material, a notice appears after saving. In other environments, use the [Python stream](graph_store.md).
