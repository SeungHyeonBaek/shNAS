# 앱 권한과 공개 편집 세션의 HTTP 검증

2026-10-17에 [실제 HTTP fixture](../scripts/r205_apps_http.py)를 실행해 **25개 검사 모두 통과**했다. [전체 결과 JSON](evidence/r210-apps-http-20261017.json)에 검사별 상태, 실행 바이너리 식별값과 검사 스트림 수를 보관한다.

| 실행 항목 | 값 |
| --- | --- |
| 서버 버전·스키마 | 2.2.3, r210-integration, schema 83 |
| source revision 표시 | `uncommitted-candidate` |
| 서버 SHA-256 | `7aee75fe19cca763266be15cf03ad1834403cb1685f630f77216a295a3fb115b` |
| 시험 코드 SHA-256 | `b44e8a86f924e647fed5b98461d713ed67f6352042a272f62567833ea7bd05dd` |
| 데이터·접속 범위 | 새 임시 디렉터리·DB·사용자, loopback 서버 두 프로세스 |
| 백신 작업자 | 실제 `catalog-worker-once`, 정상 종료, 스캔 1건 |
| 검사 스트림 | 모형 INSTREAM 서버에 RTF 26바이트를 1회 전달, 프로토콜 오류 0건 |

## 공개 편집 입력의 검사 순서

기존 시험은 legacy 환경 설정에서 가져온 Office 앱으로 편집 세션을 생성하면 HTTP 200을 기대했다. SEC03 적용 뒤에는 이 세션이 외부 편집 서버에 파일 읽기를 위임하므로, 원본과 일치하는 고정 검사 사본이 필요하다. 시험의 HTTP 200 기대는 유지하고 다음 네 검사를 추가했다.

1. 검사 앱이 없으면 Office 세션 요청이 `503 antivirus-scan-unavailable`을 반환한다.
2. 실제 관리자 앱 설치 API로 loopback 검사 endpoint와 `scan.files` 권한을 등록한다.
3. 아직 검사하지 않은 원본의 Office 세션은 `503 antivirus-scan-pending`으로 차단된다.
4. 실제 작업자가 원본의 private 사본을 만들고 INSTREAM으로 정확한 RTF 바이트를 전달한 뒤 검사 결과와 사본을 저장한다.

이후 같은 Office 세션 요청이 HTTP 200으로 세션 설정과 위임 URL을 생성한다. 검사 판정을 DB에 직접 삽입하거나 공개 파일 검사를 끄지 않는다. 앱 비활성화는 다른 프로세스의 다음 요청에 반영되며, 제거 후 서버를 재시작해도 과거 환경 설정만으로 앱이 재설치되지 않는 기존 검사도 통과했다.

나머지 기존 검사는 익명·일반 사용자의 앱 관리 거절, CSRF, 관리자 검토 계획의 무부작용, 허용 권한 축소 유지, endpoint 비공개 표시, 위험한 endpoint와 오래된 설치 계획 거절, DB 무결성을 확인한다. 기존 21개 기대 조건을 약화하지 않았다.

## 모형의 범위

INSTREAM fixture는 `127.0.0.1`에만 바인딩하고 최대 32개 연결, 스트림당 최대 1 MiB, chunk당 최대 32 KiB를 허용한다. 연결의 전체 읽기 기한은 10초다. 사전에 정한 synthetic RTF 바이트와 정확히 일치할 때만 `stream: OK`를 반환한다. 알 수 없는 명령, 다른 바이트, 초과 길이는 시험 오류다.

이 결과는 **shNAS의 앱 권한, 실제 백신 작업 경로, 검사 완료 조건과 편집 위임 설정 생성**을 검증한다. 악성코드 탐지율·실제 ClamAV 서명 DB·외부 OnlyOffice 엔진의 렌더링과 저장 동작은 별도 엔진 통합 시험 범위다. 새 보안 수정이 포함된 다른 바이너리의 합격 결과로 이 SHA-256의 결과를 대신 사용하지 않는다.

## 재현

Linux에서 loopback 소켓과 일반 파일 I/O를 사용할 수 있는 환경에서 실행한다. 명령은 기존 NAS 서버에 접속하지 않고 일회용 서버를 직접 시작하고 정리한다.

```bash
python3 scripts/r205_apps_http.py \
  --binary /path/to/candidate/shnas \
  --web web \
  --output /path/to/test-output/apps-http.json
```

합격 기준은 종료 코드 0, 결과의 `passed=true`, 모든 검사별 `passed=true`, 실제 작업자의 스캔 수가 1 이상이며 모형의 프로토콜 오류가 없는 것이다. 검사 개수와 바이너리 식별값도 결과와 함께 보관한다.
