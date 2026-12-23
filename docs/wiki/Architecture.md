# 아키텍처

shNAS는 Rust(axum 0.8, tokio) 서버 하나가 핵심 기능을 담당하고, 무거운 작업은 같은 이미지를 다른 역할로 실행한 작업자 컨테이너와 별도 렌더러 컨테이너로 나눕니다. 모든 서비스는 `compose.yaml`에 정의되어 있습니다.

## 서비스

| 서비스 | 역할 |
| --- | --- |
| `web` | API, 웹 UI 정적 파일, 공유 링크, WebDAV·CalDAV·CardDAV. `127.0.0.1:${NAS_WEB_PORT:-8080}`에만 바인딩 |
| `webdav` | WebDAV 전용 인스턴스. `127.0.0.1:${NAS_WEBDAV_PORT:-56535}` |
| `worker` | 일반 백그라운드 작업(`rust/src/workers.rs`, `jobs.rs`) |
| `catalog-worker` | 파일 카탈로그 갱신(`catalog.rs`, `catalog_watcher.rs`) |
| `media-worker` | 썸네일과 미디어 파생 파일 생성(`media.rs`) |
| `archive-dedup-worker` | 압축 작업과 중복 정리 |
| `maintenance-controller` | 백업, 스냅샷, 유지보수 일정(`maintenance.rs`, `workers.rs`) |
| `docker-helper` | Docker 소켓을 가진 유일한 서비스(`docker_helper.rs`). 네트워크와 데이터 폴더 없이 실행되고, 파일을 쓰는 서비스의 중지·시작과 문서 엔진 두 개의 메모리 한도 조절만 받습니다. 그 밖의 요청은 거절합니다 |
| `docrender` | 문서 미리보기 변환기(내부 포트 8090) |
| `office` | OnlyOffice Document Server. 다이제스트로 고정 |
| `pdf-engine` | PDF 도구 처리 |
| `samba` | 네트워크 드라이브(SMB). 누가 어느 폴더를 여는지는 `worker`가 만든 파일 하나로 받고, 데이터베이스와 키는 없습니다(`deploy/samba/`) |
| `clamav` | 백신 엔진. clamd INSTREAM으로만 접근 |

앱 센터는 Compose 밖에서 `shnas-app-center.service`(systemd)로 실행되는 Python(aiohttp) 서비스입니다. 자세한 내용은 [앱 센터](App-Center.md)를 보세요.

## 요청 흐름

```mermaid
flowchart LR
  B[브라우저 / Android / 동기화 클라이언트] --> N[TLS 게이트웨이]
  N -->|/api, /s, /d, /dav ...| W[web 컨테이너]
  N -->|/api/v2/app-center/| A[앱 센터 서비스]
  N -->|/updates/| U[shnas.cloud 업데이트 파일]
  W --> DB[(SQLite)]
  W --> FS[(NAS_ROOT 파일)]
  W --> R[docrender / office / pdf-engine]
  W --> C[clamav]
  K[worker 계열 컨테이너] --> DB
  K --> FS
```

게이트웨이는 `compose.https.yaml`의 Caddy(`deploy/caddy/Caddyfile`)나 직접 운영하는 프록시입니다. shnas.cloud가 쓰는 nginx 설정은 `deploy/nginx/shnas-gateway.conf`에 있습니다. 서버는 `NAS_TRUSTED_PROXIES`에 적힌 프록시가 보낸 전달 헤더만 신뢰합니다.

## 데이터

| 위치 | 내용 |
| --- | --- |
| `NAS_ROOT` | 사용자 파일, 보안 폴더 암호문, 스냅샷 |
| `NAS_DB` | SQLite 데이터베이스(rusqlite 0.40, 번들 빌드). 스키마는 `rust/src/db.rs` |
| `NAS_STATIC` | 웹 UI 정적 파일(기본 `/app/web`) |

## 소스 구조

`rust/src`는 약 2만 7천 줄이며 기능별 모듈로 나뉩니다. `main.rs`가 역할을 고르고 `server.rs`가 라우터를 조립합니다. `control.rs`는 관리자 API, `db.rs`는 스키마와 마이그레이션을 담당합니다. 각 기능 페이지에 해당 모듈을 적어 두었습니다.
