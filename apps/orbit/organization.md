# Intelligence Orbit 조직 모드

제품 이름은 `Intelligence <이름>`으로 표기합니다. 이 앱의 이름은 **Intelligence Orbit**입니다. 한 서버는 하나의 조직을 담당합니다. 각 사용자는 기존 [개인 설정](life.md)과 별도의 저장 키를 사용합니다. 서버는 로컬 컴퓨터에서만 접속할 수 있습니다.

## 로그인 설정

기존 설치를 업데이트할 때 [설치 스크립트](../../deploy/sources/installation.md)로 Python 의존성과 Rust 호스트를 함께 갱신하세요. 서버의 설정 파일 예시는 다음과 같습니다. 사용하지 않는 공급자는 해당 항목 전체를 생략하세요.

```json
{
  "workspace_port": 8765,
  "directory_file": "/srv/brain/private/directory.json",
  "accounts": {
    "ada": "/srv/brain/ada/life.json",
    "bob": "/srv/brain/bob/life.json"
  },
  "entra": {"tenant": "<tenant UUID>", "client_id": "<application UUID>"},
  "google": {
    "client_id": "<client ID>",
    "secret_env": "ORBIT_GOOGLE_SECRET",
    "domain": "example.com"
  }
}
```

- Microsoft Entra ID 단일 테넌트 공개 클라이언트의 리디렉션 주소로 `http://127.0.0.1:8765/callback/entra`를 등록하세요. 기밀 클라이언트에는 secret_env도 지정하세요. [Microsoft 인증 코드 흐름](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow)
- Google Workspace 웹 클라이언트의 리디렉션 주소는 `http://127.0.0.1:8765/callback/google`입니다. 승인할 도메인을 domain에 지정하세요. [Google OpenID Connect](https://developers.google.com/identity/openid-connect/openid-connect)
- 각 life.json에도 동일한 directory_file 경로를 지정하세요. 예약 실행을 포함한 모든 경로가 조직의 팀 구성을 사용합니다. 팀별 자료와 기능 제한은 디렉터리의 teams에 넣으세요. 개인 피드는 life.json에 유지하세요.
- 환경 변수는 계정별로 구분하세요. 서버에는 등록한 모든 계정의 환경 변수가 필요합니다. 설정과 디렉터리는 운영 계정 전용 폴더에 저장하세요. 폴더 권한은 0700, 파일 권한은 0600을 권장합니다.

## 조직 디렉터리

```json
{
  "organization": "Studio",
  "users": {
    "ada": {"admin": true, "active": true, "entra": "<object UUID>"},
    "bob": {"active": true, "google": "<Google sub>"}
  },
  "teams": {
    "lab": {
      "members": ["ada", "bob"],
      "feeds": {"notes": {"path": "/srv/brain/lab/notes.enc", "key_env": "LAB_NOTES_KEY"}}
    }
  }
}
```

운영자가 사용자 식별자와 계정 경로를 연결합니다. 이메일 대신 Entra의 테넌트와 oid, Google의 hd와 sub를 확인합니다. 연결이 없거나 중복되면 로그인할 수 없습니다. 동일 사용자를 두 공급자에 연결하려면 해당 사용자 항목에 두 식별자를 함께 지정하세요.

```sh
/srv/brain/venv/bin/python -B /srv/brain/deploy/sources/workspace.py /srv/brain/private/server.json
```

출력된 주소에서 로그인하세요. 로그인 시도는 5분, 세션은 8시간 동안 유효합니다. 이미 인증된 개인 개발 환경에서는 명령 끝에 `--azure-cli`를 추가할 수 있습니다. 이때 서버가 Azure CLI의 현재 테넌트와 Graph 사용자 ID를 확인한 후 일회용 주소를 표시합니다. 여러 사람이 사용하는 컴퓨터에서는 이 옵션을 사용하지 마세요.

## 조직 관리와 활동 알림

개인 작업 공간의 조직 관리에서 조직 이름, 계정 활성 상태, 관리자 역할과 팀 구성을 변경합니다. 관리자는 자신의 역할이나 활성 상태를 변경할 수 없습니다. 팀별 출처를 펼쳐 사용자의 접근을 제한하거나 검색 근거에 표시된 문서 ID를 추가하세요. 제한을 해제해도 원본 서비스의 읽기 권한이 있어야 문서를 볼 수 있습니다. 이 변경은 Intelligence Orbit에만 적용됩니다.

화면이 열려 있으면 약 3초 간격으로 목표 상태와 승인 대기 건수 변화를 확인합니다. 활동 알림은 앱 안에서 표시됩니다. 관계 그래프는 서버에서 색인을 읽고 선택한 항목의 연결을 한 번에 16개씩 표시합니다. 이름 검색은 최대 50개 후보를 제시합니다. 페이지를 넘기는 동안 색인이 바뀌면 첫 페이지부터 다시 조회합니다. 이름 검색은 저장된 이름을 순차적으로 검사합니다. 원본 피드와 권한 검사는 여전히 Rust 호스트 메모리를 사용합니다. [구성 진단과 색인 복구](readiness.md)를 참고하세요.
