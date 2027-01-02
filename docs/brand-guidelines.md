# Intelligence 브랜드 가이드라인 v1.0

> 최종 수정: 2027-01-02
> 상태: 초안. 앱에는 아직 적용하지 않았습니다.

[브랜드북](brand-book.html)에서 같은 규칙을 그림과 견본으로 볼 수 있습니다. 두 문서가 다르면 이 문서를 따릅니다.

## Quick Reference

| 항목 | 값 |
| --- | --- |
| 한 줄 정의 | 개인과 팀을 위한 세컨드 브레인이자 에이전트 하네스 |
| 태그라인 | 근거로 답하고, 승인받고 움직여요. |
| 영문 태그라인 | Cites before it answers. Asks before it acts. |
| Primary Color | #1049C9 |
| Secondary Color | #16181D |
| Accent Color | #ECF24E |
| Primary Font | Pretendard(Web, Windows, Linux), 시스템 서체(iOS, macOS, Android) |
| 인용문 서체 | Noto Serif KR(모든 환경) |
| Voice | 근거 있게, 담담하게, 결정은 사람에게 |
| 한국어 문체 | 화면과 제품 소개는 해요체, 버튼과 상태는 명사형, 개발 문서는 합니다체 |

## 1. 브랜드 전략

### 왜 존재하는가

개인의 메모와 일정, 팀의 문서와 대화는 여러 곳에 흩어져 있습니다. AI가 이를 모아 답하더라도 출처를 모르면 믿기 어렵고, 허락 없이 움직이면 맡기기 어렵습니다. Intelligence는 기억을 한곳에서 찾게 하고, AI가 무엇을 보고 무엇을 했는지 확인하게 합니다.

### 포지셔닝

> Intelligence는 자기 지식을 AI에게 맡기면서도 통제권은 쥐고 있으려는 개인과 팀을 위한 세컨드 브레인입니다. 답에는 원문 근거를 붙이고, 외부에 보내는 변경은 승인받은 뒤 실행합니다.

- **세컨드 브레인**은 기억하고 찾는 일을 가리킵니다. 메모, 문서, 일정, 대화를 연결합니다.
- **에이전트 하네스**는 AI가 일하는 환경을 가리킵니다. 권한, 예산, 승인, 실행 기록을 관리합니다.

일반 사용자에게는 세컨드 브레인을 먼저 말합니다. 개발자와 운영자에게는 에이전트 하네스를 함께 소개합니다. 처음 쓸 때는 “AI의 권한과 승인, 실행 기록을 관리하는 환경”이라고 풀어 씁니다.

### 브랜드 아이디어: 반열린 구간

제품은 답의 근거를 원문 속 구간 `[시작, 끝)`으로 기록합니다. 이 표기가 로고와 브랜드의 출발점입니다.

- `[`는 닫혀 있습니다. 답은 원문의 정확한 지점에서 시작합니다.
- `)`는 열려 있습니다. 다음 결정은 사람이 내립니다.

### 핵심 메시지와 근거

| 메시지 | 대상이 궁금해하는 것 | 제품 근거 |
| --- | --- | --- |
| 답마다 원문을 확인할 수 있어요. | 이 답을 믿어도 되나? | [근거와 한계](knowledge-agent.md#evidence-and-limits) |
| 근거를 찾지 못하면 답을 보류해요. | 모르는 것을 지어내지 않나? | [근거와 한계](knowledge-agent.md#evidence-and-limits) |
| 외부에 보내는 변경은 승인한 내용 그대로 실행해요. | AI가 마음대로 움직이지 않나? | [실행 절차와 승인](orbit-architecture.md#workflow-ownership) |
| 개인 공간과 팀 공간을 나눠요. | 내 메모가 팀에 보이지 않나? | [지식 에이전트의 범위](knowledge-agent.md) |

메시지는 제품이 실제로 하는 일까지만 말합니다. 앱마다 지원하는 기능이 다르므로 앱을 소개할 때는 그 앱에서 확인한 기능만 씁니다. “환각 없음”, “완벽한 보안”, “모든 앱 연결”은 근거가 없으므로 쓰지 않습니다. 현재 범위와 남은 차이는 [기능 비교](parity.md)에서 확인합니다.

### 소개 문구

**짧게:** Intelligence는 개인과 팀을 위한 세컨드 브레인이에요. 근거로 답하고, 승인받고 움직여요.

**조금 더 길게:** 메모와 문서, 일정은 쌓이는데 필요할 때 찾기는 어려워요. Intelligence는 흩어진 기록에서 답을 찾고 근거가 된 원문을 함께 보여 줘요. 일정을 바꾸는 것처럼 외부에 영향을 주는 일은 먼저 제안하고, 승인한 내용만 실행해요.

**개발자에게:** Intelligence는 개인과 팀의 지식을 다루는 Rust 기반 에이전트 하네스예요. 범위별 권한, 원문 인용, 승인, 실행 기록을 코어에서 처리하고 네이티브 서버와 Cloudflare Workers에서 동작해요.

## 2. 이름

| 이름 | 쓰임 |
| --- | --- |
| Intelligence | 마스터 브랜드. 지식 코어와 하네스, 모든 앱을 아우르는 이름 |
| Intelligence + 앱 이름 | Intelligence에 속한 앱의 이름 |

앱 이름과 기호는 아래처럼 정합니다. Orbit만 실제 앱이고, 나머지는 규칙을 보여 주려고 지어낸 예시입니다.

| 앱 이름 | 기호 | 구분 |
| --- | --- | --- |
| Intelligence Orbit | `Or` | 실제 앱. 개인과 팀의 작업 공간 |
| Intelligence Notes | `Nt` | 예시. `No`는 ‘아니요’로 읽혀 `t`를 골랐습니다. |
| Intelligence Tasks | `Ta` | 예시 |
| Intelligence Office | `Of` | 예시 |
| Intelligence Maps | `Ma` | 예시 |

Intelligence의 모든 앱은 이 문서의 로고 체계, 색, 서체, 문체를 함께 씁니다. 앱은 이름과 두 글자 기호로만 구분하고, 색이나 그림 심벌을 따로 만들지 않습니다.

- 본문에서는 `Intelligence`로 씁니다. 로고의 괄호, 한글 음차, 약칭 `INT`는 쓰지 않습니다.
- 처음 언급할 때는 `Intelligence, 개인과 팀을 위한 세컨드 브레인`처럼 설명을 붙입니다. 이름이 일반 명사여서 이름만으로는 제품을 알기 어렵고 검색에서도 구분되지 않습니다.
- 앱 이름은 단독으로 쓰지 않습니다. `Orbit`, `Notes`가 아니라 `Intelligence Orbit`, `Intelligence Notes`로 씁니다.
- 브랜드 전체를 말할 때는 `Intelligence`, 특정 앱의 화면이나 기능을 말할 때는 그 앱의 전체 이름을 씁니다. 특정 앱 하나를 Intelligence 전체처럼 소개하지 않습니다.
- 새 기능에 별도 브랜드를 만들지 않습니다. 검색, 목표, 승인처럼 하는 일로 부릅니다.

## 3. Color Palette

색은 종이 문서에서 가져왔습니다. 검정은 인쇄된 원문, 레몬은 형광펜으로 표시한 근거, 파랑은 사람이 펜으로 남긴 결정입니다.

### Primary Colors

| 이름 | Hex | 쓰임 |
| --- | --- | --- |
| Pen Blue | #1049C9 | 주요 동작, 링크, 포커스, 선택 |
| Pen Blue Dark | #0B379B | 누르거나 올려놓은 상태 |

### Secondary Colors

| 이름 | Hex | 쓰임 |
| --- | --- | --- |
| Print Ink | #16181D | 로고, 제목, 본문, 어두운 바탕 |

### Accent Colors

| 이름 | Hex | 쓰임 |
| --- | --- | --- |
| Evidence Lemon | #ECF24E | 답의 근거가 된 문장 |

### Neutral Palette

| 이름 | Hex | 쓰임 |
| --- | --- | --- |
| Paper | #FFFFFF | 기본 바탕 |
| Surface | #F3F4F2 | 보조 영역 |
| Muted Ink | #585D67 | 보조 글자 |
| Control | #858A94 | 입력란과 컨트롤 테두리 |
| Rule | #D9DBD6 | 장식용 구분선 |

### Semantic Colors

| 상태 | 밝은 테마 | 어두운 테마 | 쓰임 |
| --- | --- | --- | --- |
| Success | #1B7040 | #7BD39A | 완료가 확인된 결과 |
| Warning | #9A4B00 | #FFB36B | 확인이 필요한 상태 |
| Error | #B9232B | #FF9A9A | 실패와 되돌릴 수 없는 동작 |

상태색에는 항상 글자나 아이콘을 함께 씁니다.

### 색의 역할

- 레몬은 근거에만 씁니다. 버튼, 경고, 배지, 장식에는 쓰지 않습니다. 예외는 마크의 구간 안쪽뿐입니다.
- 파랑은 사람이 고르거나 결정하는 곳에 씁니다. AI가 만든 글임을 나타내는 색으로 쓰지 않습니다.
- AI 전용 색은 두지 않습니다. 보라색 그라데이션, 빛나는 구체, 반짝이 기호도 쓰지 않습니다.
- 레몬과 흰색의 대비는 1.21:1입니다. 흰 바탕 위에 레몬색 글자나 아이콘을 두지 않고, 인용 부호나 출처 링크로도 근거임을 알립니다.
- 레몬을 넓은 바탕이나 말풍선에 쓰지 않습니다. 검정과 함께 넓게 쓰면 한국에서는 카카오톡이 먼저 떠오를 수 있습니다.

### 어두운 테마

밝은 색을 뒤집지 않고 역할마다 따로 정했습니다.

| 역할 | Hex |
| --- | --- |
| 바탕 | #16181D |
| 보조 영역 | #20232A |
| 글자 | #F1F2EF |
| 보조 글자 | #A9AEB8 |
| 동작 | #8DB0FF |
| 누르거나 올려놓은 동작 | #B3CAFF |
| 동작 위 글자 | #16181D |
| 근거 바탕 | #45480F |
| 근거 글자 | #F5F8A8 |
| 컨트롤 | #737986 |
| 구분선 | #343841 |

### 대비

WCAG 2.2 AA를 기준으로 계산했습니다. 일반 글자는 4.5:1, 컨트롤과 큰 글자는 3:1을 넘어야 합니다.

| 조합 | 대비 |
| --- | ---: |
| Print Ink / Paper | 17.76:1 |
| Muted Ink / Surface | 5.99:1 |
| Pen Blue / Paper | 7.45:1 |
| Print Ink / Evidence Lemon | 14.70:1 |
| Control / Surface | 3.14:1 |
| 어두운 테마 동작 / 보조 영역 | 7.33:1 |
| 어두운 테마 근거 글자 / 근거 바탕 | 8.63:1 |

## 4. Typography

### 플랫폼별 서체

| 환경 | 본문과 제목 | 인용문 |
| --- | --- | --- |
| Web | Pretendard. 접속한 운영체제와 관계없이 같습니다. | Noto Serif KR |
| Windows, Linux 앱 | Pretendard | Noto Serif KR |
| iOS, macOS 앱 | 시스템 서체. SF Pro와 Apple SD Gothic Neo가 적용됩니다. | Noto Serif KR |
| Android 앱 | 시스템 서체 | Noto Serif KR |

iOS, macOS, Android의 본문과 제목에는 서체 파일을 넣지 않고 플랫폼의 텍스트 스타일을 씁니다. 사용자가 바꾼 글자 크기와 굵기도 따릅니다. Web, Windows, Linux에는 Pretendard를 함께 배포해 설치 여부와 관계없이 같은 모습으로 보여 줍니다.

### 인용문

제품이 하는 말은 산세리프로, 원문에서 그대로 가져온 말은 Noto Serif KR로 씁니다. 서체만 보아도 AI가 정리한 문장과 원문을 구분할 수 있습니다.

- 원문을 글자 그대로 옮긴 구간에만 씁니다. 요약하거나 번역한 문장은 본문 서체로 씁니다.
- 굵기는 400, 크기는 주변 본문과 같게 하고 줄 높이는 1.75로 합니다. 기울임은 쓰지 않습니다.
- 서체만으로 구분하지 않습니다. 인용 부호와 출처 링크를 함께 둡니다.
- 코드와 로그를 인용할 때는 고정폭 서체를 씁니다.

Noto Serif KR은 현대 한글 11,172자와 한자, 가나를 담고 있어 사용자가 저장한 원문을 폭넓게 표시합니다. SIL Open Font License로 배포됩니다. 전체 가변 파일은 약 23MB이므로 Web에서는 `unicode-range`로 나눈 WOFF2를 씁니다. 네이티브 앱에는 400 굵기만 넣습니다. TTF 기준으로 약 14MB이고, 한자를 빼면 약 8MB입니다. 용량을 줄이려고 글자를 덜어 낼 때는 빠진 글자가 시스템 서체로 표시되는지 확인합니다.

### Font Stack

```css
--font-heading: 'Pretendard', 'Noto Sans KR', 'Noto Sans CJK KR', sans-serif;
--font-body: 'Pretendard', 'Noto Sans KR', 'Noto Sans CJK KR', sans-serif;
--font-quote: 'Noto Serif KR', 'Noto Serif CJK KR', 'AppleMyungjo', serif;
--font-mono: 'ui-monospace', 'Cascadia Code', 'Noto Sans Mono', monospace;
```

이 스택은 Web, Windows, Linux용입니다. 인용문 서체는 모든 환경에서 같습니다. 고정폭 서체는 코드, ID, 해시처럼 글자를 정확히 대조할 때만 씁니다.

### 크기

Web, Windows, Linux의 기준입니다. iOS, macOS, Android는 플랫폼의 텍스트 스타일을 따릅니다.

| 역할 | 크기 | 굵기 | 줄 높이 |
| --- | --- | --- | --- |
| 표제 | 40px, 작은 화면 32px | 700 | 1.2 |
| 화면 제목 | 24px | 700 | 1.35 |
| 구역 제목 | 18px | 600 | 1.45 |
| 본문 | 16px | 400 | 1.65 |
| 인용문 | 16px | 400 | 1.75 |
| 조밀한 화면의 본문 | 15px | 400 | 1.6 |
| 보조 글자 | 13px | 400 | 1.5 |

한글 문단에는 `word-break: keep-all`과 `overflow-wrap: anywhere`를 함께 씁니다. 숫자를 비교하는 표에는 `tabular-nums`를 씁니다.

로고타이프는 Atkinson Hyperlegible Next를 윤곽선으로 바꾼 그림입니다. 대문자 `I`와 소문자 `l`이 뚜렷이 구분되어 골랐습니다. 제품 글꼴로는 쓰지 않습니다.

## 5. Logo Usage

### 파일

| 쓰임 | 밝은 바탕 | 어두운 바탕 |
| --- | --- | --- |
| 로고타이프 | [wordmark.svg](../assets/logos/wordmark.svg) | [wordmark-reversed.svg](../assets/logos/wordmark-reversed.svg) |
| Intelligence Orbit 로고타이프 | [wordmark-orbit.svg](../assets/logos/wordmark-orbit.svg) | [wordmark-orbit-reversed.svg](../assets/logos/wordmark-orbit-reversed.svg) |
| 마크, 한 색 | [mark.svg](../assets/logos/mark.svg) | [mark-reversed.svg](../assets/logos/mark-reversed.svg) |
| 마크, 컬러 | [mark-color.svg](../assets/logos/mark-color.svg) | [mark-color-reversed.svg](../assets/logos/mark-color-reversed.svg) |
| 브랜드 아이콘 원본 | [app-icon.svg](../assets/logos/app-icon.svg) | [app-icon-dark.svg](../assets/logos/app-icon-dark.svg) |
| 브랜드 파비콘 | [favicon.svg](../assets/logos/favicon.svg) | 같은 파일이 테마에 맞춰 바뀝니다. |
| Orbit 아이콘, 32px 이상 | [app-icon-orbit.svg](../assets/logos/app-icon-orbit.svg) | [app-icon-orbit-dark.svg](../assets/logos/app-icon-orbit-dark.svg) |
| Orbit 아이콘, 24px 이하 | [app-icon-orbit-small.svg](../assets/logos/app-icon-orbit-small.svg) | [app-icon-orbit-small-dark.svg](../assets/logos/app-icon-orbit-small-dark.svg) |
| Orbit 파비콘 | [favicon-orbit.svg](../assets/logos/favicon-orbit.svg) | 같은 파일이 테마에 맞춰 바뀝니다. |

- 자리가 있으면 로고타이프를, 정사각형이거나 좁으면 마크를 씁니다. 둘 다 괄호가 있으므로 나란히 놓지 않습니다.
- 마크는 16단위 격자에 그렸습니다. 여백은 마크 너비의 4분의 1 이상 둡니다.
- 최소 크기는 한 색 마크 16px, 컬러 마크 24px, 로고타이프 너비 120px입니다.
- 앱 로고타이프는 `[Intelligence)` 뒤에 앱 이름을 보통 굵기로 붙입니다. 앱 이름은 괄호 안에 넣지 않습니다. 새 앱도 [wordmark-orbit.svg](../assets/logos/wordmark-orbit.svg)와 같은 크기와 간격을 따릅니다.
- 아이콘 파일은 모서리를 깎지 않은 원본입니다. 모양은 각 플랫폼이 잘라냅니다.
- 이미지의 대체 텍스트는 `Intelligence` 또는 앱의 전체 이름입니다. 옆에 같은 이름이 글자로 있으면 장식으로 처리합니다.

### 앱 아이콘

브랜드는 한 글자 `[I)`, 앱은 원소 기호처럼 대문자 하나와 소문자 하나를 괄호로 감쌉니다. 글자 수만 보아도 브랜드와 앱이 구분됩니다.

- 기호는 앱 이름의 첫 두 글자를 씁니다. 다른 앱과 겹치거나 `No`처럼 다른 뜻으로 읽히면 첫 글자와 뒤쪽 글자 하나를 씁니다.
- 괄호 높이는 모든 앱이 같습니다. 1024px 원본에서 420px입니다. 글자 폭에 맞춰 괄호 사이만 넓히고, 글자를 누르거나 늘리지 않습니다.
- 괄호를 포함한 너비는 800px를 넘기지 않습니다. 넘으면 폭이 좁은 글자를 고릅니다.
- 32px 이상에서는 괄호와 레몬 영역을 함께 씁니다. 24px 이하에서는 괄호와 레몬을 빼고 글자만 크게 씁니다.
- 브랜드 아이콘 `[I)`는 단독으로 쓰므로 앱 아이콘보다 크게 그립니다. 1024px 원본에서 괄호 높이는 560px입니다. 앱과 한 줄에 놓을 때는 괄호 높이를 앱에 맞춥니다.
- 글자는 로고타이프와 같은 Atkinson Hyperlegible Next를 윤곽선으로 바꿔 씁니다.
- 기호는 아이콘에만 씁니다. 본문과 메뉴에서는 앱의 전체 이름을 씁니다.

### 하지 않을 것

- `)`를 `]`로 바꾸거나 좌우를 뒤집지 않습니다. 열린 오른쪽이 이 로고의 뜻입니다.
- 레몬 영역을 괄호 밖으로 넓히거나 다른 색으로 바꾸지 않습니다.
- 글자를 입력해 로고를 흉내 내지 않습니다. 정해진 SVG를 씁니다.
- 그라데이션, 그림자, 외곽선, 회전을 더하지 않습니다.

### 구간 그래픽

포스터, 발표 자료, 빈 화면의 그림에서는 괄호가 다른 말을 감쌀 수 있습니다. 예를 들면 `[우리 팀)`이나 `[지난주 회의)`입니다. 한 화면에 하나만 씁니다. 버튼, 메뉴, 본문에서는 오타로 읽히므로 쓰지 않습니다.

## 6. Voice & Tone

### Brand Personality

| 성격 | 설명 |
| --- | --- |
| **근거 있는** | 출처와 범위를 함께 말합니다. |
| **담담한** | 결과를 부풀리지 않고 짧게 씁니다. |
| **맡기는** | 선택지를 내놓고 결정은 사람에게 맡깁니다. |
| **분명한** | 제안, 승인, 전송, 완료를 구분합니다. |

### Core Attributes

| 속성 | 지키는 기준 |
| --- | --- |
| **확인 가능** | 답에서 원문으로 바로 이동합니다. |
| **통제 가능** | 외부에 보내는 변경은 먼저 승인받습니다. |
| **범위 분리** | 개인 공간과 팀 공간을 항상 구분해 표시합니다. |

### 한국어 문체

제품의 기본 문체는 담백한 해요체입니다. 자리에 따라 세 가지 문체를 나눠 씁니다.

| 자리 | 문체 | 예 |
| --- | --- | --- |
| 화면, 알림, 오류, 도움말, 제품 소개 | 해요체 | 일정을 저장했어요. |
| 버튼, 메뉴, 상태 배지, 표 제목 | 명사형 | 승인, 전송 대기 |
| 개발 문서, 운영 안내 | 합니다체 | 서버를 다시 시작합니다. |

- 결과부터 말하고, 필요하면 다음에 할 일을 한 문장으로 덧붙입니다.
- 빼도 뜻이 같은 말은 지웁니다. 전문 용어는 쉬운 말로 풉니다.
- 한 화면에서 해요체와 합니다체를 섞지 않습니다. 삭제나 권한 변경처럼 중요한 안내도 해요체로 쓰고, 위험은 문장 내용과 버튼 이름으로 분명히 알립니다.
- 결정을 물을 때는 “~할까요?”, 할 일을 안내할 때는 “~해 주세요”나 “~해 보세요”를 씁니다. “~하시겠어요?”처럼 높임을 겹치지 않습니다.
- 버튼에는 `승인`처럼 동작의 이름을 씁니다. `승인하기`, `승인할게요`로 늘리지 않습니다.
- 감정을 짐작하거나 대신 표현하지 않습니다. “걱정되시죠?”, “아쉽지만”은 쓰지 않습니다.
- AI를 사람처럼 부르거나 감정이 있는 것처럼 쓰지 않습니다.
- 인용한 원문의 문체는 바꾸지 않습니다.

### 상황별 문장

| 상황 | 쓰기 | 피하기 |
| --- | --- | --- |
| 답을 찾음 | 문서 2개에서 찾았어요. | AI가 완벽한 답을 찾았어요! |
| 근거 없음 | 근거를 찾지 못했어요. 다른 이름이나 날짜로 질문해 보세요. | 죄송해요, 잘 모르겠어요. |
| 승인 요청 | 금요일 3시 회의를 일정에 추가할까요? | AI가 일정을 최적화했어요. |
| 승인 직후 | 승인했어요. 캘린더로 보내기를 기다리고 있어요. | 완료! |
| 전송 결과를 모름 | 전송됐는지 확인하지 못했어요. 캘린더를 먼저 확인해 주세요. | 오류가 발생했어요. 다시 시도해 주세요. |
| 서로 다른 근거 | 서로 다른 근거가 있어요. 원문을 확인해 주세요. | 가장 정확한 답을 골랐어요. |
| 기록 삭제 | 이 기록을 삭제할까요? 되돌릴 수 없어요. | 정말 지우시겠어요? |

### 용어

| 쓰는 말 | 뜻 | 섞어 쓰지 않는 말 |
| --- | --- | --- |
| 작업 공간 | 개인 또는 팀의 범위 | 스페이스, 워크스페이스 |
| 근거 | 답을 뒷받침하는 원문의 구간 | 소스, 레퍼런스 |
| 제안 | 아직 승인하지 않은 변경 | 추천 실행 |
| 승인 | 표시된 변경을 실행해도 좋다는 사람의 결정 | 확인, 완료 |
| 목표 | 에이전트에게 맡긴 조사나 계획 | 미션, 태스크 |

### Forbidden Phrases

- 환각 없음 (보장할 수 없습니다.)
- 혁신적인 (무엇이 달라지는지 알 수 없습니다.)
- AI 비서 (제품 범위를 좁히고 사람처럼 보이게 합니다.)
- 알아서 처리 (승인 과정을 숨깁니다.)
- 마법처럼 (동작 방식을 감춥니다.)
- 완전 자동화 (실제 승인 절차와 맞지 않습니다.)

## 7. 이미지와 움직임

- 실제 문서, 메모, 일정처럼 제품이 다루는 대상을 보여 줍니다. 견본 자료에는 견본이라고 적습니다.
- 뇌, 로봇, 회로, 우주, 반짝이 기호로 AI를 표현하지 않습니다.
- 아이콘은 24px 격자에 두께 1.75px의 선으로 그립니다. 모서리는 작게 둥글립니다.
- 근거가 나타날 때 레몬색이 글을 읽는 방향으로 한 번 칠해질 수 있습니다. 180ms 안에 끝내고, 동작 줄이기 설정에서는 바로 표시합니다.

### Base Prompt Template

```
Flat editorial illustration of everyday paper documents. White paper (#FFFFFF), black print (#16181D), one passage marked in lemon highlighter (#ECF24E), one handwritten mark in blue pen (#1049C9). Plain background, soft daylight, generous empty space. No readable text, no logos.
```

### Visual Don'ts

| Avoid | Reason |
| --- | --- |
| 뇌, 로봇, 회로 | 다른 AI 제품과 구분되지 않습니다. |
| 보라색 그라데이션과 빛나는 구체 | AI를 신비하게 보이게 합니다. |
| 레몬색 장식 | 근거를 뜻하는 신호가 흐려집니다. |

## 8. 토큰과 적용

[design-tokens.css](../assets/design-tokens.css)와 [design-tokens.json](../assets/design-tokens.json)에 같은 값이 있습니다. 이 문서가 기준이며, 값을 바꿀 때는 세 파일과 [브랜드북](brand-book.html)을 함께 고칩니다. 브랜드북은 로고와 CSS 토큰을 `assets`에서 바로 불러오지만, 색상표의 값과 예문, 예시 앱 아이콘은 직접 적혀 있습니다. CSS 토큰은 `data-theme` 속성을 먼저 따르고, 속성이 없으면 운영체제 설정을 따릅니다.

`brand` 스킬의 동기화 스크립트는 JSON의 기본 색 단계만 다시 만듭니다. `role` 값과 CSS는 직접 고칩니다.

아래는 Intelligence Orbit의 적용 목록입니다. 현재 이전 모습이 남아 있으므로 브랜드를 적용할 때 바꿉니다. 다른 앱은 앱마다 목록을 따로 만듭니다.

| 대상 | 현재 | 바꿀 내용 |
| --- | --- | --- |
| [Web 스타일](../apps/orbit/workspace/style.css) | 보라색 `#5247cb`, Pretendard 지정 | 역할 토큰 적용, Pretendard와 Noto Serif KR 파일 함께 배포 |
| [Web 화면](../apps/orbit/workspace/index.html) | 궤도 모양 심벌, 빈 파비콘 | Intelligence Orbit 로고타이프와 Orbit 파비콘 |
| Orbit의 Android, Apple 앱 아이콘 | 브랜드 아이콘 없음 | `[Or)` 아이콘과 작은 버전 |
| [Android 앱](../apps/android/src/main/kotlin/io/intelligence/orbit/MainActivity.kt) | 남보라색 계열 | Pen Blue와 어두운 테마 색, 인용문 서체. 본문은 시스템 서체 유지 |
| [Apple 앱](../apps/apple/Orbit/App.swift) | `.indigo` | Pen Blue와 어두운 테마 색, 인용문 서체. 본문은 시스템 서체 유지 |
| Web, Android, Apple 앱 문구 | 해요체와 합니다체가 섞여 있음 | 6장의 문체에 맞춰 통일 |

## Changelog

| 버전 | 날짜 | 변경 |
| --- | --- | --- |
| 1.0 | 2027-01-02 | 첫 가이드라인 |
