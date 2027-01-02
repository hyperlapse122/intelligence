# Intelligence brand guidelines v1.3

> Last updated: 2027-01-02
> Status: Draft. Not applied to the apps yet.

The [brand book](brand-book.html) shows the same rules with pictures and samples. If the two documents differ, follow this one.

The product's interface and introductions are in Korean. Korean text in this document is copy to use as written, or an example of the Korean writing style. The English beside it gives the meaning.

## Quick Reference

| Item | Value |
| --- | --- |
| One-line definition | A second brain and agent harness for people and teams (개인과 팀을 위한 세컨드 브레인이자 에이전트 하네스) |
| Korean tagline | 근거로 답하고, 승인받고 움직여요. |
| English tagline | Cites before it answers. Asks before it acts. |
| Primary Color | #1049C9 |
| Secondary Color | #16181D |
| Accent Color | #ECF24E |
| Primary Font | Pretendard (Web, Windows, Linux), system font (iOS, macOS, Android) |
| Quote typeface | Noto Serif KR (every environment) |
| Icons | SF Symbols (Apple), Material Symbols (Android), Lucide (Web, Windows, Linux) |
| Voice | Grounded in evidence, calm, decisions stay with people |
| Korean writing style | 해요체 for screens and product introductions, nouns for buttons and states |
| Documentation | English. A document that must be in Korean uses 합니다체. |

## 1. Brand strategy

### Why it exists

A person's notes and calendar, and a team's documents and conversations, are scattered across many places. Even when AI gathers them into an answer, the answer is hard to trust without its source, and AI that acts without permission is hard to rely on. Intelligence lets people find what they remember in one place, and check what the AI looked at and what it did.

### Positioning

> Intelligence is a second brain for people and teams who want to hand their knowledge to AI and keep control of it. It attaches source evidence to its answers and makes outbound changes only after approval.

- **Second brain** (세컨드 브레인) refers to remembering and finding. It connects notes, documents, calendars and conversations.
- **Agent harness** (에이전트 하네스) refers to the environment where AI works. It manages permissions, budgets, approvals and run records.

Lead with the second brain for general users. Introduce the agent harness as well for developers and operators. On first use, explain it as “AI의 권한과 승인, 실행 기록을 관리하는 환경” (an environment that manages the AI's permissions, approvals and run records).

### Brand idea: the half-open interval

The product records the evidence for an answer as an interval of the source, `[start, end)`. The logo and the brand start from this notation.

- `[` is closed. An answer starts at an exact point in the source.
- `)` is open. A person makes the next decision.

### Key messages and evidence

| Message | The question it answers | Product evidence |
| --- | --- | --- |
| 답마다 원문을 확인할 수 있어요. (You can check the source of every answer.) | Can I trust this answer? | [Evidence and limits](../apps/orbit/legacy/docs/knowledge-agent.md#evidence-and-limits) |
| 근거를 찾지 못하면 답을 보류해요. (It withholds an answer when it finds no evidence.) | Does it make things up? | [Evidence and limits](../apps/orbit/legacy/docs/knowledge-agent.md#evidence-and-limits) |
| 외부에 보내는 변경은 승인한 내용 그대로 실행해요. (It runs outbound changes exactly as approved.) | Does the AI act on its own? | [Workflow ownership and approval](orbit-architecture.md#workflow-ownership) |
| 개인 공간과 팀 공간을 나눠요. (Personal and team spaces are separate.) | Can my team see my notes? | [Scope of the knowledge agent](../apps/orbit/legacy/docs/knowledge-agent.md) |

A message claims only what the product does. Features differ by app, so describe an app only with features confirmed in that app. Do not write “환각 없음” (no hallucinations), “완벽한 보안” (perfect security) or “모든 앱 연결” (connects every app), because nothing supports them. See the [feature comparison](parity.md) for the current scope and the remaining gaps.

### Introductions

**Short:** Intelligence는 개인과 팀을 위한 세컨드 브레인이에요. 근거로 답하고, 승인받고 움직여요.

Meaning: Intelligence is a second brain for people and teams. It answers from evidence and acts once approved.

**Longer:** 메모와 문서, 일정은 쌓이는데 필요할 때 찾기는 어려워요. Intelligence는 흩어진 기록에서 답을 찾고 근거가 된 원문을 함께 보여 줘요. 일정을 바꾸는 것처럼 외부에 영향을 주는 일은 먼저 제안하고, 승인한 내용만 실행해요.

Meaning: Notes, documents and events pile up, and they are hard to find when you need them. Intelligence finds answers in scattered records and shows the source behind them. It proposes anything with an outside effect first, such as changing an event, and runs only what you approve.

**For developers:** Intelligence는 개인과 팀의 지식을 다루는 Rust 기반 에이전트 하네스예요. 범위별 권한, 원문 인용, 승인, 실행 기록을 코어에서 처리하고 네이티브 서버와 Cloudflare Workers에서 동작해요.

Meaning: Intelligence is a Rust agent harness for personal and team knowledge. Its core handles scoped permissions, source quotes, approvals and run records, and it runs on native servers and Cloudflare Workers.

## 2. Names

| Name | Use |
| --- | --- |
| Intelligence | The master brand. It covers the knowledge core, the harness and every app. |
| Intelligence + app name | The name of an app that belongs to Intelligence |

App names and symbols work as follows. Only Orbit is a real app. The others are invented to show the rule.

| App name | Symbol | Status |
| --- | --- | --- |
| Intelligence Orbit | `Or` | Real app. A workspace for people and teams |
| Intelligence Notes | `Nt` | Example. `No` reads as the word “no”, so the symbol uses `t`. |
| Intelligence Tasks | `Ta` | Example |
| Intelligence Office | `Of` | Example |
| Intelligence Maps | `Ma` | Example |

Every Intelligence app shares the logo system, colors, typefaces and writing style in this document. Tell apps apart only by name and two-letter symbol. Do not give an app its own color or pictorial symbol.

- Write `Intelligence` in body text. Do not use the logo's brackets, a Hangul transliteration or the abbreviation `INT`.
- Add a description at first mention, such as `Intelligence, 개인과 팀을 위한 세컨드 브레인` (Intelligence, a second brain for people and teams). The name is a common noun, so it does not identify the product by itself or stand out in search.
- Do not use an app name alone. Write `Intelligence Orbit` and `Intelligence Notes`, not `Orbit` and `Notes`.
- Use `Intelligence` for the whole brand, and an app's full name for that app's screens and features. Do not present one app as if it were all of Intelligence.
- Do not create a separate brand for a new feature. Name it by what it does, such as search, goals or approval.

## 3. Color Palette

The colors come from paper documents. Black is the printed source, lemon is evidence marked with a highlighter, and blue is a decision someone wrote in pen.

### Primary Colors

| Name | Hex | Use |
| --- | --- | --- |
| Pen Blue | #1049C9 | Primary actions, links, focus, selection |
| Pen Blue Dark | #0B379B | Pressed and hover states |

### Secondary Colors

| Name | Hex | Use |
| --- | --- | --- |
| Print Ink | #16181D | Logo, headings, body text, dark backgrounds |

### Accent Colors

| Name | Hex | Use |
| --- | --- | --- |
| Evidence Lemon | #ECF24E | The sentence that supports an answer |

### Neutral Palette

| Name | Hex | Use |
| --- | --- | --- |
| Paper | #FFFFFF | Default background |
| Surface | #F3F4F2 | Secondary areas |
| Muted Ink | #585D67 | Secondary text |
| Control | #858A94 | Borders of inputs and controls |
| Rule | #D9DBD6 | Decorative dividers |

### Semantic Colors

| State | Light theme | Dark theme | Use |
| --- | --- | --- | --- |
| Success | #1B7040 | #7BD39A | A result confirmed as complete |
| Warning | #9A4B00 | #FFB36B | A state that needs checking |
| Error | #B9232B | #FF9A9A | Failures and irreversible actions |

Always pair a state color with text or an icon.

### Color roles

- Use lemon only for evidence. Do not use it on buttons, warnings, badges or decoration. The only exception is the area inside the interval of the mark.
- Use blue where a person chooses or decides. Do not use it to mark text that AI wrote.
- There is no color for AI. Purple gradients, glowing orbs and sparkles are not used either.
- The contrast between lemon and white is 1.21:1. Do not put lemon text or icons on a white background, and mark evidence with quotation marks or a source link as well.
- Do not use lemon on large backgrounds or speech bubbles. In Korea, large areas of lemon and black can bring KakaoTalk to mind first.

### Dark theme

Each role has its own dark value. The light colors are not inverted.

| Role | Hex |
| --- | --- |
| Background | #16181D |
| Secondary area | #20232A |
| Text | #F1F2EF |
| Secondary text | #A9AEB8 |
| Action | #8DB0FF |
| Pressed or hovered action | #B3CAFF |
| Text on an action | #16181D |
| Evidence background | #45480F |
| Evidence text | #F5F8A8 |
| Control | #737986 |
| Divider | #343841 |

### Contrast

The ratios are calculated against WCAG 2.2 AA. Normal text needs at least 4.5:1. Controls and large text need at least 3:1.

| Pair | Contrast |
| --- | ---: |
| Print Ink / Paper | 17.76:1 |
| Muted Ink / Surface | 5.99:1 |
| Pen Blue / Paper | 7.45:1 |
| Print Ink / Evidence Lemon | 14.70:1 |
| Control / Surface | 3.14:1 |
| Dark theme action / secondary area | 7.33:1 |
| Dark theme evidence text / evidence background | 8.63:1 |

## 4. Typography and dimensions

### Typefaces by platform

| Environment | Body text and headings | Quotes |
| --- | --- | --- |
| Web | Pretendard. The same on every visitor's operating system. | Noto Serif KR |
| Windows and Linux apps | Pretendard | Noto Serif KR |
| iOS and macOS apps | System font. SF Pro and Apple SD Gothic Neo apply. | Noto Serif KR |
| Android app | System font | Noto Serif KR |

On iOS, macOS and Android, do not bundle a typeface for body text and headings. Use the platform's text styles, which also follow the text size and weight the person chose. On Web, Windows and Linux, ship Pretendard so text looks the same whether or not it is installed.

### Quotes

Set the product's own words in sans serif, and words taken verbatim from a source in Noto Serif KR. The typeface alone shows which sentences the AI wrote and which are the source.

- Use it only for a passage copied word for word. Set summaries and translations in the body typeface.
- Use weight 400, the size of the surrounding body text and a line height of 1.75. Do not italicize.
- Do not rely on the typeface alone. Add quotation marks and a source link.
- Use a monospaced typeface when you quote code or logs.

Noto Serif KR contains all 11,172 modern Hangul syllables, Hanja and kana, so it displays a wide range of the sources people save. It is distributed under the SIL Open Font License. The full variable file is about 23 MB, so the Web uses WOFF2 split by `unicode-range`. Native apps include only weight 400. That is about 14 MB as TTF, or about 8 MB without Hanja. If you remove characters to save space, check that the missing ones appear in the system font.

### Font Stack

```css
--font-heading: 'Pretendard', 'Noto Sans KR', 'Noto Sans CJK KR', sans-serif;
--font-body: 'Pretendard', 'Noto Sans KR', 'Noto Sans CJK KR', sans-serif;
--font-quote: 'Noto Serif KR', 'Noto Serif CJK KR', 'AppleMyungjo', serif;
--font-mono: 'ui-monospace', 'Cascadia Code', 'Noto Sans Mono', monospace;
```

This stack is for Web, Windows and Linux. The quote typeface is the same in every environment. Use the monospaced typeface only where characters must be compared exactly, such as code, IDs and hashes.

### Sizes

These apply to Web, Windows and Linux. iOS, macOS and Android follow the platform's text styles.

| Role | Size | Weight | Line height |
| --- | --- | --- | --- |
| Display | 40px, 32px on small screens | 700 | 1.2 |
| Screen title | 24px | 700 | 1.35 |
| Section title | 18px | 600 | 1.45 |
| Body | 16px | 400 | 1.65 |
| Quote | 16px | 400 | 1.75 |
| Body on dense screens | 15px | 400 | 1.6 |
| Caption | 13px | 400 | 1.5 |

In Korean paragraphs, use `word-break: keep-all` with `overflow-wrap: anywhere`. In tables that compare numbers, use `tabular-nums`.

The logotype is Atkinson Hyperlegible Next converted to outlines. It was chosen because the capital `I` and the lowercase `l` are clearly different. Do not use it as a product typeface.

### Corners and spacing

These apply to Web, Windows and Linux. iOS, iPadOS, macOS and Android follow their system components and platform guidelines.

| Place | Token | Value |
| --- | --- | ---: |
| Corners of buttons and inputs | `radius-control` | 8px |
| Corners of cards | `radius-card` | 12px |
| Corners of dialogs | `radius-dialog` | 16px |
| Space within one group | `space-within` | 8px |
| Space between controls | `space-controls` | 12px |
| Padding inside cards and dialogs | `space-card` | 24px |
| Space between groups | `space-group` | 32px |
| Minimum height of buttons and inputs | `size-control` | 40px |

## 5. Logo Usage

### Files

| Use | Light background | Dark background |
| --- | --- | --- |
| Logotype | [wordmark.svg](../assets/logos/wordmark.svg) | [wordmark-reversed.svg](../assets/logos/wordmark-reversed.svg) |
| Intelligence Orbit logotype | [wordmark-orbit.svg](../assets/logos/wordmark-orbit.svg) | [wordmark-orbit-reversed.svg](../assets/logos/wordmark-orbit-reversed.svg) |
| Mark, one color | [mark.svg](../assets/logos/mark.svg) | [mark-reversed.svg](../assets/logos/mark-reversed.svg) |
| Mark, color | [mark-color.svg](../assets/logos/mark-color.svg) | [mark-color-reversed.svg](../assets/logos/mark-color-reversed.svg) |
| Brand icon source | [app-icon.svg](../assets/logos/app-icon.svg) | [app-icon-dark.svg](../assets/logos/app-icon-dark.svg) |
| Brand favicon | [favicon.svg](../assets/logos/favicon.svg) | The same file changes with the theme. |
| Orbit icon, 32px and larger | [app-icon-orbit.svg](../assets/logos/app-icon-orbit.svg) | [app-icon-orbit-dark.svg](../assets/logos/app-icon-orbit-dark.svg) |
| Orbit icon, 24px and smaller | [app-icon-orbit-small.svg](../assets/logos/app-icon-orbit-small.svg) | [app-icon-orbit-small-dark.svg](../assets/logos/app-icon-orbit-small-dark.svg) |
| Orbit favicon | [favicon-orbit.svg](../assets/logos/favicon-orbit.svg) | The same file changes with the theme. |

- Use the logotype where there is room, and the mark in a square or narrow space. Both have brackets, so do not place them side by side.
- The mark is drawn on a 16-unit grid. Leave clear space of at least a quarter of the mark's width.
- The minimum sizes are 16px for the one-color mark, 24px for the color mark and 120px wide for the logotype.
- An app logotype adds the app name in regular weight after `[Intelligence)`. The app name does not go inside the brackets. New apps follow the same size and spacing as [wordmark-orbit.svg](../assets/logos/wordmark-orbit.svg).
- The icon files are sources with square corners. Each platform crops the shape.
- The alternative text of an image is `Intelligence` or the app's full name. If the same name appears as text beside it, treat the image as decorative.

### App icons

The brand wraps one letter in the brackets, `[I)`. An app wraps one capital and one lowercase letter, like a chemical element symbol. The number of letters alone separates the brand from the apps.

- A symbol uses the first two letters of the app name. If it matches another app or reads as another word, as `No` does, use the first letter and a later one.
- The bracket height is the same for every app: 420px in the 1024px source. Widen only the space between the brackets to fit the letters. Do not squeeze or stretch the letters.
- The width including the brackets is at most 800px. If it is wider, choose a narrower letter.
- At 32px and larger, use the brackets and the lemon area together. At 24px and smaller, remove both and enlarge the letters.
- The brand icon `[I)` stands alone, so it is drawn larger than the app icons. Its bracket height is 560px in the 1024px source. When it sits in a row with apps, match its bracket height to theirs.
- The letters are Atkinson Hyperlegible Next converted to outlines, as in the logotype.
- Use symbols only in icons. In body text and menus, use the app's full name.

### What not to do

- Do not change `)` to `]` or flip the logo. The open right side is what the logo means.
- Do not extend the lemon area past the brackets or change its color.
- Do not type text to imitate the logo. Use the supplied SVGs.
- Do not add gradients, shadows, outlines or rotation.

### Interval graphics

In posters, presentations and illustrations for empty screens, the brackets may wrap other words, such as `[우리 팀)` (our team) or `[지난주 회의)` (last week's meeting). Use only one per screen. Do not use them in buttons, menus or body text, where they read as a typo.

## 6. Voice & Tone

### Brand Personality

| Trait | Description |
| --- | --- |
| **Grounded** | States the source and the scope together. |
| **Calm** | Writes briefly and does not inflate results. |
| **Deferring** | Offers options and leaves the decision to the person. |
| **Clear** | Separates proposed, approved, sent and complete. |

### Core Attributes

| Attribute | Standard |
| --- | --- |
| **Verifiable** | People go straight from an answer to its source. |
| **Controllable** | Outbound changes need approval first. |
| **Scoped** | The interface always shows whether a space is personal or a team's. |

### Korean writing style

The product's default style is a plain 해요체, the polite informal style. The style depends on where the text appears.

| Place | Style | Example |
| --- | --- | --- |
| Screens, notifications, errors, help, product introductions | 해요체 | 일정을 저장했어요. (The event is saved.) |
| Buttons, menus, status badges, table headings | Nouns | 승인 (approval), 전송 대기 (waiting to send) |
| A document that must be in Korean | 합니다체, the formal style | 서버를 다시 시작합니다. (Restart the server.) |

- State the result first. If needed, add the next step in one sentence.
- Delete words that do not change the meaning. Replace technical terms with plain ones.
- Do not mix 해요체 and 합니다체 on one screen. Use 해요체 even for important notices such as deletion or permission changes, and make the risk clear through the content of the sentence and the button name.
- Use “~할까요?” to ask for a decision, and “~해 주세요” or “~해 보세요” to tell the person what to do. Do not stack honorifics, as in “~하시겠어요?”.
- A button names the action, such as `승인`. Do not lengthen it to `승인하기` or `승인할게요`.
- Do not guess or voice the person's feelings. Do not write “걱정되시죠?” (you must be worried) or “아쉽지만” (unfortunately).
- Do not address AI as a person or write as if it has feelings.
- Do not change the writing style of a quoted source.

### Sentences by situation

Use the Korean as written. The English under each situation gives the meaning of the sentence to write.

| Situation | Write | Avoid |
| --- | --- | --- |
| Answer found<br>Found in 2 documents. | 문서 2개에서 찾았어요. | AI가 완벽한 답을 찾았어요! |
| No evidence<br>No evidence found. Try asking with a different name or date. | 근거를 찾지 못했어요. 다른 이름이나 날짜로 질문해 보세요. | 죄송해요, 잘 모르겠어요. |
| Approval request<br>Add the Friday 3:00 meeting to the calendar? | 금요일 3시 회의를 일정에 추가할까요? | AI가 일정을 최적화했어요. |
| Right after approval<br>Approved. Waiting to send it to the calendar. | 승인했어요. 캘린더로 보내기를 기다리고 있어요. | 완료! |
| Delivery result unknown<br>Could not confirm that it was sent. Check the calendar first. | 전송됐는지 확인하지 못했어요. 캘린더를 먼저 확인해 주세요. | 오류가 발생했어요. 다시 시도해 주세요. |
| Conflicting evidence<br>The evidence disagrees. Check the sources. | 서로 다른 근거가 있어요. 원문을 확인해 주세요. | 가장 정확한 답을 골랐어요. |
| Deleting a record<br>Delete this record? This cannot be undone. | 이 기록을 삭제할까요? 되돌릴 수 없어요. | 정말 지우시겠어요? |

### Terms

| Use | Meaning | Do not mix with |
| --- | --- | --- |
| 작업 공간 (workspace) | The scope of a person or a team | 스페이스, 워크스페이스 |
| 근거 (evidence) | The interval of the source that supports an answer | 소스, 레퍼런스 |
| 제안 (proposal) | A change that is not approved yet | 추천 실행 |
| 승인 (approval) | A person's decision that the change shown may run | 확인, 완료 |
| 목표 (goal) | Research or a plan handed to an agent | 미션, 태스크 |

### Forbidden Phrases

- 환각 없음 (No hallucinations. We cannot guarantee it.)
- 혁신적인 (Innovative. It does not say what changes.)
- AI 비서 (AI assistant. It narrows the product and makes it sound like a person.)
- 알아서 처리 (Handles it on its own. It hides the approval step.)
- 마법처럼 (Like magic. It hides how the product works.)
- 완전 자동화 (Full automation. It does not match the approval process.)

## 7. Images and motion

- Show what the product handles, such as real documents, notes and calendars. Label sample material as a sample.
- Do not represent AI with brains, robots, circuits, space or sparkles.
- When evidence appears, lemon may sweep across it once in the reading direction. Finish within 180ms, and show it at once when the reduce motion setting is on.

### Icons

| Environment | Icons | Standard |
| --- | --- | --- |
| iOS, iPadOS, macOS | SF Symbols | Match the weight and size to the text style beside the icon. |
| Android | Material Symbols | Use one style throughout. |
| Web, Windows, Linux | Lucide | Set the stroke width to 1.75px on the 24px grid. |

- Do not apply the brand stroke width to SF Symbols or Material Symbols.
- Draw an icon only when the set lacks it. Use a 1.75px stroke on a 24px grid, with slightly rounded corners.
- Do not use a sparkle from any set to represent AI.
- An icon may draw on or off once when that adds to the meaning of progress, completion or direction. Use Draw On and Draw Off in SF Symbols on Apple, and a vector animation with the same effect on Android. When the reduce motion setting is on, show the icon at once.

### Base Prompt Template

```
Flat editorial illustration of everyday paper documents. White paper (#FFFFFF), black print (#16181D), one passage marked in lemon highlighter (#ECF24E), one handwritten mark in blue pen (#1049C9). Plain background, soft daylight, generous empty space. No readable text, no logos.
```

### Visual Don'ts

| Avoid | Reason |
| --- | --- |
| Brains, robots, circuits | They look like every other AI product. |
| Purple gradients and glowing orbs | They make AI look mysterious. |
| Lemon decoration | It weakens the signal that means evidence. |

## 8. Tokens and rollout

[design-tokens.css](../assets/design-tokens.css) and [design-tokens.json](../assets/design-tokens.json) hold the same values. This document is the source of truth. When a value changes, update all three files, the [brand book](brand-book.html) and [DESIGN.md](../DESIGN.md) together. The brand book loads the logos and CSS tokens directly from `assets`, but its color table values, example sentences and example app icons are written in the file. The CSS tokens follow the `data-theme` attribute first, then the operating system setting when the attribute is absent.

The sync script in the `brand` skill regenerates only the base color steps in the JSON file. Edit the `role` values and the CSS by hand.

The list below is for Intelligence Orbit. It still has the earlier look, so change these items when you apply the brand. Each other app gets its own list.

| Target | Now | Change |
| --- | --- | --- |
| [Web styles](../apps/orbit/legacy/workspace/style.css) | Purple `#5247cb`, Pretendard named | Apply the role tokens and ship the Pretendard and Noto Serif KR files |
| [Web screen](../apps/orbit/legacy/workspace/index.html) | Orbit-shaped symbol, empty favicon | Intelligence Orbit logotype and Orbit favicon |
| Orbit's Android and Apple app icons | No brand icon | The `[Or)` icon and its small version |
| [Android app](../apps/orbit/android/src/main/kotlin/io/intelligence/orbit/MainActivity.kt) | Indigo shades | Pen Blue, dark theme colors and the quote typeface. Keep the system font for body text |
| [Apple app](../apps/orbit/apple/Orbit/App.swift) | `.indigo` | Pen Blue, dark theme colors and the quote typeface. Keep the system font for body text |
| Text in the Web, Android and Apple apps | Mixes 해요체 and 합니다체 | Match the writing style in section 6 |

## Changelog

| Version | Date | Change |
| --- | --- | --- |
| 1.3 | 2027-01-02 | Translated the guidelines into English and made English the language of documentation |
| 1.2 | 2027-01-02 | Added corners, spacing and control height for Web, Windows and Linux |
| 1.1 | 2027-01-02 | Added icon sets for each platform and rules for icon animation |
| 1.0 | 2027-01-02 | First guidelines |
