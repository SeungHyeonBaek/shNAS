# 한국어 문서 추출·선택적 OCR·검색 출처 계약

기준: 2026-10-17 구현 후보, SRCH01–02 / schema 79 추가분. 이후 schema 80 이상과 함께 적용한다. 이 문서는 구현된 동작과 검증 범위를 설명한다. 실제 한국어 문서 정답 집합의 recall@20 95%, 다른 NAS 제품보다 우수한 검색 품질, 현재 운영 서버 배포 완료를 의미하지 않는다. 전체 합격 기준은 [개선계획서](IMPROVEMENT_PLAN_2026-10-17.md#srch02-한국어-문서-추출과-ocr)를 따른다.

## 1. 지원 범위와 검색 결과

| 입력 | 추출 경로 | 검색 결과의 출처 |
| --- | --- | --- |
| 일반 텍스트·코드 | 서버의 크기 제한된 파일 디스크립터 읽기, Unicode NFC 정규화 | 파일, 본문 발췌 |
| HWP 5.0 | 별도 `shnas document-extract` 프로세스에서 CFB·본문 레코드 파싱 | 1부터 시작하는 구역·문단 |
| HWPX | 별도 프로세스에서 OPF spine 순서로 본문 XML 파싱 | 1부터 시작하는 구역·문단 |
| PDF | Poppler의 페이지별 텍스트 추출 | 원본 PDF 페이지, `page_kind=source` |
| Office 문서 | LibreOffice PDF 변환 후 페이지별 추출 | 변환된 PDF 페이지, `page_kind=rendered` |
| 스캔 PDF의 텍스트가 적은 페이지 | 범위 관리자가 OCR을 허용한 경우에만 래스터 변환·Tesseract | 해당 PDF/변환 PDF 페이지 |
| PNG/JPEG/WebP/TIFF/BMP | OCR 허용 시 제한된 프레임 변환·Tesseract | 이미지 프레임, `page_kind=image` |

Office 확장자는 기존 변환기의 시도 대상이다. 확장자가 목록에 있다고 해서 모든 제작 도구·문서 버전의 변환 성공을 보증하지 않는다. HWP 5.0 외 버전, HWP 배포용 문서·변경 추적 등 지원하지 않는 구조, 암호화/보호 문서, 잘못된 문서, 예산 초과 문서는 구분된 사유를 반환한다. HWPX XML은 UTF-8을 지원한다. 내장 OLE·스크립트·외부 관계·미리보기 텍스트를 본문 대신 사용하지 않는다.

HWP/HWPX의 페이지 수는 레이아웃 엔진 없이는 확정할 수 없어 문단 수로 만들지 않는다. Office의 페이지 번호는 LibreOffice가 만든 PDF의 페이지이며, 원래 편집기에서 보이는 페이지 번호와 다를 수 있다. 이미지의 페이지는 프레임 번호다. 화면은 이 세 종류를 구분한다.

검색은 기존 파일명·경로 후보와 FTS5 본문 후보를 병합한다. 본문 결과에 `file_id`, `content_version`, `snippet`, `source_locations`, `text_language`, `extraction_method`를 더한다. 위치는 문서당 최대 3개다. 한 문단에 모든 검색어가 있으면 그 문단을 우선하고, 검색어가 여러 문단에 흩어져 있으면 일부 검색어를 포함하는 위치를 제시한다. 결과의 기존 열기 동작은 해당 파일이 있는 폴더로 이동한다. PDF 뷰어의 특정 페이지로 직접 이동하는 기능은 이 변경에 포함하지 않는다.

한국어 본문과 질의는 NFC 정규화를 사용한다. FTS5 `unicode61`의 단어 접두어 검색이며 한국어 형태소 분석기를 추가한 것은 아니다. 복합어 중간의 부분 문자열, 숫자·날짜·띄어쓰기 변형의 적합성은 별도 정답 집합으로 평가해야 한다. 의미 검색·임베딩·외부 AI 전송은 구현하거나 활성화하지 않았다.

## 2. OCR 동의와 현재 권한

OCR은 모든 범위에서 기본적으로 꺼져 있다. 개인 홈 소유자는 자신의 `home`을, 관리자는 `shared`와 명시적인 `home:<user-id>`를 관리할 수 있다. 팀은 현재 소유자 또는 현재 `manage` 사용자/그룹 권한이 있어야 한다. 관리자라는 이유만으로 팀 OCR 설정을 변경할 수 없다. 게스트는 설정을 변경하지 못한다.

정책 조회·변경과 검색은 공통 `auth::scope_root_checked` 및 검색 SQL의 현재 권한 조건을 사용한다. 현재 사용자 활성 상태, 비밀번호 변경 요구, 세션 epoch, 게스트 활성 설정, 팀 사용자·그룹 권한을 확인한다. 후보 집합에 권한·태그·즐겨찾기를 적용한 뒤 정렬·LIMIT을 적용한다. Vault는 서버의 평문 색인 범위에 포함하지 않는다. Vault 키를 서버에 보관하거나 잠금 상태의 평문을 색인하는 예외도 만들지 않았다.

OCR 정책의 `version`은 낙관적 동시성 값이다. 바꿀 때는 읽었던 버전을 제출해야 한다. 같은 값으로 저장하면 버전을 올리지 않는다. 설정이 달라지면 한 SQLite 트랜잭션에서 정책 버전을 올리고 PDF·Office·이미지의 기존 본문, FTS 항목, 문단 위치를 제거하며 대기 작업과 재색인 상태를 갱신한다. 일반 텍스트·HWP·HWPX는 OCR 설정에 영향을 받지 않는다.

이미 실행 중인 작업은 결과 게시 전에 현재 정책 버전을 다시 확인한다. 동의를 철회한 뒤 과거 OCR 결과를 다시 게시할 수 없다. 이미 시작한 계산이 순간적으로 멈춘다고 보증하지는 않는다. 제한된 변환 작업이 종료될 수 있으나 결과는 폐기되고 새 정책으로만 재색인된다. PDF·Office는 OCR을 끈 뒤에도 내장 텍스트를 다시 추출한다. 이미지에는 `ocr-disabled` 상태가 기록되며 파일을 열거나 변환기에 보내지 않는다.

## 3. API와 화면

기존 세션·파일 접근·쓰기 요청 CSRF 검사를 그대로 적용한다.

```http
GET /api/v2/search/policy?scope=home
GET /api/v2/search/status?scope=home
POST /api/v2/search/policy
Content-Type: application/json

{"v":1,"scope":"home","ocr_enabled":true,"languages":"kor+eng","policy_version":1}
```

정책 응답 예시:

```json
{
  "v": 1,
  "scope": "home",
  "ocr_enabled": false,
  "languages": "kor+eng",
  "version": 1,
  "can_manage": true,
  "processing": "local-docrender",
  "external_ai": false,
  "vault_plaintext_index": false
}
```

허용 언어는 `kor`, `eng`, `kor+eng`, `eng+kor`다. 임의 언어명·경로·명령 옵션을 받아 실행하지 않는다. 저장 버전 충돌은 HTTP 409 `search-policy-changed`다. `text_language=und`는 내장 본문의 언어를 판별하지 않았다는 뜻이다. OCR의 언어 값은 인식에 사용한 설정이며 자동 언어 감지 결과나 정확도 점수가 아니다.

기존 검색 응답의 `fulltext`와 새 상태 API는 다음 정보를 제공한다.

| 필드 | 의미 |
| --- | --- |
| `counts` | 기존 호환용 현재 문서 상태 수 |
| `states` | `ready`, `queued`, `pending`, `empty`, `failed`, `too_large`, `encrypted`, `unsupported`, `ocr_disabled`별 현재 파일 수 |
| `exclusions` | 현재 권한으로 볼 수 있는 최근 실패·일부 추출·경고 문서 최대 50개와 원인 |
| `policy` | 현재 범위 OCR 허용·언어·버전·변경 가능 여부 |
| `capabilities` | 프로토콜·시도 대상 형식·상한·설정 존재 여부 |

`converter_configured`는 서비스 URL과 비밀키 환경변수의 존재를 나타낸다. 실행 가능 여부·설치된 언어 데이터는 내부 docrender `/health`의 개별 도구·텍스트 처리 항목으로 확인한다. URL 설정만으로 OCR 엔진이 정상 설치되었다고 표시하지 않는다.

검색 화면에서 본문 상태 수와 제외 사유, 출처 위치, OCR 설정을 제공한다. 미지원·암호화·OCR 비활성·변환기 없음·시간 초과·처리 실패를 구분한다. 화면의 비동기 응답은 로그인 세대와 현재 범위가 맞아야 적용하여 이전 계정·이전 범위 응답을 표시하지 않는다.

## 4. 파일 버전, 작업 임대, 원자적 게시

작업은 내구성 `core_jobs` 큐의 `fulltext.extract`이며 요청 처리 중 파일 트리를 재순회하거나 OCR을 실행하지 않는다. 버전 3 작업 payload에는 `namespace`, `path`, `content_version`, `policy_version`이 들어간다. 파일은 `O_NOFOLLOW`로 열고 디스크립터를 유지한다. 카탈로그의 크기·device·inode·mtime_ns·ctime_ns와 열린 파일의 값을 비교하고, 추출 뒤 열린 파일과 현재 경로의 identity를 다시 확인한다.

본문 저장 트랜잭션은 아래 조건을 모두 다시 검사한다.

1. 현재 카탈로그의 `file_id`, `content_version`, 크기, 나노초 시각, device, inode가 추출한 원본과 같다.
2. 현재 OCR 정책 버전이 작업의 버전과 같다.
3. 작업이 `running`이고 소유자·lease fence가 일치하며 DB 시각 기준 임대가 살아 있다.

본문, 본문 FTS, 문단 byte 범위, 문단 FTS, 언어·방법·페이지 수를 같은 트랜잭션에 저장한다. 실패·빈 본문·삭제는 이전 본문과 문단 검색 항목을 제거한다. 검색 SQL에도 현재 파일·내용·정책 버전 조건을 적용한다. 오래된 작업은 새 문서에 실패 상태를 덮어쓰거나 새 본문을 삭제할 수 없다.

본문의 UTF-8 byte 범위는 정규화된 문자열 기준이며 문자 중간을 가리킬 수 없다. 반환 JSON은 버전·알려진 필드·메서드·언어·범위·출력량을 다시 검증한다. 문단 FTS는 contentless 테이블로 본문 문자열을 두 번째 보관하지 않는다. 문단 삭제 트리거가 검색 항목을 같이 삭제한다.

인증된 사용자의 내부 색인은 위 원본 identity 계약을 사용한다. 공개·게스트에게 파일이나 파생물을 내보내는 별도 경로는 SEC02/SEC03의 검사된 private artifact FD를 사용한다. 내부 본문 추출 완료를 바이러스 검사 완료나 공개 허가로 취급하지 않는다. 비협조적 외부 writer의 모든 쓰기를 파일 메타데이터만으로 선형화했다고 주장하지 않는다.

## 5. 실행 격리와 자원 한도

HWP/HWPX 파서는 `shnas document-extract <kind> <private-input> <text-limit>` 별도 프로세스로 실행된다. CLI 진입점은 서버 설정·DB·Tokio 서버를 초기화하지 않는다. 기존 SEC05 `render_process::isolated_command`를 사용하여 읽기 전용 입력과 쓰기 가능한 작업 디렉터리를 분리한다. PDF·LibreOffice·ImageMagick·Tesseract도 같은 제한된 변환 실행 경로를 사용한다. 부모 프로세스는 시간·출력 상한을 적용하고 자식 프로세스 그룹을 정리한다. 공통 scheduler의 `fulltext.extract` 자원 예약도 유지한다. OS sandbox가 준비되지 않은 서비스에서는 성공한 것처럼 진행하지 않는다.

| 제한 | 기본값 | 허용 범위·고정 상한 |
| --- | --- | --- |
| `NAS_FULLTEXT_SOURCE_MAX_BYTES` | 64 MiB | 1–256 MiB |
| `NAS_FULLTEXT_RESULT_MAX_BYTES` | 4 MiB | 64 KiB–16 MiB |
| `NAS_FULLTEXT_QUEUE_BATCH` | 2,048개 | 32–20,000개 |
| `NAS_DOCRENDER_TIMEOUT` / `DOCRENDER_TIMEOUT` | 120초 | 1–600초; 문서 변환 전체 예산 |
| `DOCRENDER_TEXT_MAX_BYTES` | 4 MiB | 64 KiB–16 MiB; 호출자의 더 작은 한도 우선 |
| `DOCRENDER_TEXT_MAX_PAGES` | 100페이지 | 1–500페이지 |
| `DOCRENDER_OCR_PAGE_MAX_PIXELS` | 16 × 1024² 픽셀 | 1–64 × 1024² |
| `DOCRENDER_OCR_TOTAL_MAX_PIXELS` | 256 × 1024² 픽셀 | 1–1024 × 1024² |
| docrender 동시 변환 | 2개 | 1–8개 |
| 문서별 출처 구간 | 4,096개 | 고정 상한 |
| HWPX ZIP 항목·총 선언 확장 크기 | — | 4,096개·128 MiB |
| HWPX XML·manifest·구역 | — | XML 8 MiB, manifest 1 MiB, 구역 512개 |
| XML 깊이·이벤트 | — | 깊이 64, 이벤트 1,000,000개 |
| HWP 확장 본문 | — | 구역 8 MiB, 전체 64 MiB, 레코드 1,000,000개 |

도커 Compose는 페이지·픽셀 제한을 각각 `NAS_DOCRENDER_TEXT_MAX_PAGES`, `NAS_DOCRENDER_OCR_PAGE_MAX_PIXELS`, `NAS_DOCRENDER_OCR_TOTAL_MAX_PIXELS`에서 전달한다. OCR 허용은 이 환경변수와 별개로 DB의 범위 정책에서 선택해야 한다.

PDF는 페이지별 내장 텍스트의 영문·숫자·문자 개수가 25개 미만이고 OCR이 허용되었을 때 해당 페이지를 인식한다. OCR용 PDF 래스터의 긴 변은 최대 4,096 픽셀이며 남은 픽셀 예산에 맞춘다. 이미지 입력은 변환 전 프레임 수와 치수를 확인하고, 실제 생성된 PNG의 IHDR 치수도 다시 확인한다. 텍스트·페이지·구간 상한으로 일부만 추출하면 `truncated` 및 `text-budget`, `page-budget`, `segment-budget` 등 경고를 남긴다. 압축/명령 출력 예산을 넘거나 문서 구조 검증을 통과하지 못하면 문서를 실패 처리한다.

본문 응답 JSON은 최대 `2 × text_max + 4096 × 256 + 65536` 바이트로 제한한다. 실패 응답은 8 KiB까지만 읽는다. 비밀키·원본 문서를 자식 환경변수나 외부 AI에 전달하지 않는다. 변환 입력과 페이지 PNG는 private 임시 디렉터리 수명에 묶여 정리된다.

## 6. 재시작·재시도·마이그레이션

Schema 79는 기존 카탈로그 namespace를 `fulltext_schedule_state`에 등록해 업그레이드 뒤 필요한 문서부터 다시 색인한다. 기존 버전 없는 작업은 새 결과를 게시하지 못한다. 기존 PDF/Office 문서는 현재 OCR 정책 세대를 거쳐야 다시 현재 본문으로 인정한다. 일반 텍스트는 기존 내용 버전 조건을 유지한다.

대규모 namespace는 한 번에 제한된 배치만 큐에 넣는다. `pending` 재스케줄 상태는 DB에 남고 큐가 줄어들면 다음 배치를 채운다. OCR이 꺼진 이미지만 배치 전체를 차지해도 다음 배치로 진행한다. 처리 중 프로세스가 죽으면 공통 jobs 복구가 만료 임대를 회수한다. 깨우기 신호는 commit 뒤 전송하며 신호 손실은 worker의 재조회로 복구한다.

암호화·명시적 미지원·문서 구조 오류·문서 예산 초과·OCR 비활성은 동일한 내용과 정책에서 자동으로 무한 재시도하지 않는다. 변환기 일시 불능·시간 초과 등은 공통 큐의 제한된 재시도를 사용한다. 이미 실패한 문서는 파일 내용이나 OCR 정책이 바뀌어 새 유효 작업이 생겨야 다시 처리된다. 본문·위치·정책 테이블의 외래키/삭제 트리거는 사용자·팀 삭제와 함께 정리한다.

## 7. 검증과 남은 합격 항목

2026-10-17 통합 schema 82 빌드에서 `document_extract::tests` **7/7**, 현재 권한 검색 행렬을 포함한 `filtered_search_tests` **5/5**가 통과했다. 이후 schema 83 후보에서 `fulltext::` **22/22**, `docrender::ocr_contract_tests` **4/4**가 통과했다. 실제 ZIP/CFB fixture로 spine 순서, 한글 정규화, 중첩 문단, raw-deflate와 extended record, 바이너리 컨트롤 건너뛰기, 암호화·잘못된 XML·외부 entity·압축 예산을 검사했다. 본문 시험은 파일 버전 변경, 임대 탈취, 정책 철회, 본문/문단 검색 항목 제거, 과거 작업 게시 거절, 2,048개 OCR 비활성 배치 이후 재개를 포함한다. 실제 namespace root를 변경하는 시험은 이전 저장 위치에서 읽어 둔 본문의 늦은 저장이 `fulltext-source-changed`로 거절되고 기존 검색 본문이 제거되는지 확인했다. 이 이동 시험의 native binding은 일반 임시 파일시스템에 만든 합성 fixture이며 실제 ZFS/Btrfs 장치 시험을 대신하지 않는다. `web/app.js` 구문 검사도 통과했다.

최신 본문·OCR 실행 결과는 `shnas-fulltext-final-tests.log`와 `shnas-srch02-ocr-integration-tests.log`에 기록했다. 자동 단위 시험은 실제 Poppler·LibreOffice·ImageMagick·Tesseract 조합의 이미지 빌드 및 격리 실행을 대체하지 않는다. 다음을 통과하기 전 SRCH02의 제품 합격 또는 recall 목표 달성을 선언하지 않는다.

- 고정 버전 docrender 이미지 빌드와 실제 HWP/HWPX/PDF/스캔 PDF/다중 프레임 TIFF의 정상·손상·암호화 입력 실행.
- 한국어 문서 1,000건 이상·질의 200개 이상의 권한별 정답 집합, 복합어·숫자·날짜·띄어쓰기·파일명과 본문 결합 질의의 recall@20 평가.
- 해당 정답 집합에서 허가되지 않은 결과·snippet·위치 0건, 권한 철회·정책 철회·원본 교체·삭제 직후의 노출 시험.
- 실제 컨테이너에서 자원 포화, 프로세스 종료, 재시작, OCR opt-out 도중 실행 중 변환의 게시 거절 시험.
- 검색·OCR 설정 화면의 실제 브라우저 사용성, 모바일 배치, 원문 위치 표시 검증.

## 8. 형식·도구 출처와 고지

본 제품은 한글과컴퓨터의 한글 문서 파일(.hwp) 공개 문서를 참고하여 개발하였습니다.

- 한컴 [HWP 5.0 revision 1.3 공개 형식 문서](https://cdn.hancom.com/link/docs/%ED%95%9C%EA%B8%80%EB%AC%B8%EC%84%9C%ED%8C%8C%EC%9D%BC%ED%98%95%EC%8B%9D_5.0_revision1.3.pdf), [HWP 파싱 안내](https://tech.hancom.com/python-hwp-parsing-1/), [HWPX 형식 안내](https://tech.hancom.com/hwpxformat/), [HWPX 파싱 안내](https://tech.hancom.com/python-hwpx-parsing-1/).
- `cfb = 0.15.0`: Rust CFB 구조 처리, MIT, upstream MSRV 1.74. [소스와 manifest](https://github.com/mdsteele/rust-cfb), [동봉 고지](third_party/cfb-LICENSE). HWP 문단 해석은 shNAS의 제한된 파서에서 수행한다.
- Alpine 3.22 `poppler-utils = 25.04.0-r0`: [공식 패키지 정보](https://pkgs.alpinelinux.org/package/v3.22/main/x86_64/poppler-utils), [Poppler 도구 매뉴얼](https://manpages.debian.org/testing/poppler-utils/pdftoppm.1.en.html).
- Alpine 3.22 `tesseract-ocr = 5.5.0-r2`, `tesseract-ocr-data-kor = 5.5.0-r2`, `tesseract-ocr-data-eng = 5.5.0-r2`: [공식 한국어 패키지 정보](https://pkgs.alpinelinux.org/package/v3.22/community/x86_64/tesseract-ocr-data-kor), [Tesseract 명령행 문서](https://tesseract-ocr.github.io/tessdoc/Command-Line-Usage.html). 인식 언어 데이터 경로는 설치된 고정 디렉터리만 허용한다.

패키지는 Dockerfile에서 고정하며 소프트웨어·언어 데이터의 배포 고지는 각 패키지의 라이선스에 따른다. 실제 배포 이미지와 패키지 버전은 릴리스 검증 자료로 별도 기록한다. 과거 schema 58의 추출/성능 검증 기록은 [이전 문서](SHNAS_FULLTEXT_SEARCH.md)에 보존한다.
