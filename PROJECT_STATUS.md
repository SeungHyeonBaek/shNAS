# shNAS 프로젝트 현황

## 상태

이 문서는 구현 중단 시점의 인수인계 기록입니다. 현재 소스는 대규모 기능 확장과 보안 강화를 포함하지만 **최종 배포 승인 상태가 아닙니다**.

- 작업 디렉터리: `/home/ubuntu/my/shNAS`
- 서비스 도메인: `https://shnas.cloud`
- 구조: Python 표준 라이브러리 HTTP 서버, SQLite, 정적 HTML/CSS/JavaScript, Docker Compose, Samba, WebDAV, nginx/Let's Encrypt
- Ultragoal 원장: `.gjc/_session-019f8db2-0259-7000-b15e-be06b958b45b/ultragoal/`
- 중단 시점 활성 작업: `G024 — Bind publication to retained descriptors`
- 원장 상태: 활성 1개, 대기 4개, 리뷰 차단 23개

## 구현된 주요 기능

### 인증과 사용자 관리

- 다중 사용자 계정과 관리자 사용자 관리
- 사용자별 저장공간 할당량 및 예약 기반 초과 차단
- 비밀번호 기반 로그인과 세션 관리
- TOTP 2단계 인증, 복구 코드, 버전형 AES-GCM 비밀키 보관
- 전용 TOTP 키링과 레거시 자격 증명 재암호화 마이그레이션
- 로그인·보안 관련 감사 로그와 민감 오류 정규화

### 파일 관리

- 웹 파일 목록, 업로드, 다운로드, 미리보기, 폴더 생성, 이름 변경, 이동, 복사, 삭제
- 버전 기록과 복원
- 휴지통 이동·복원·영구 삭제
- 태그, 즐겨찾기, 최근 파일, 검색, 관리자 저장공간 대시보드
- 재개 가능한 청크 업로드와 서버 권위 offset
- 업로드 세션 lease/fence/generation, 할당량 예약, 충돌 없는 게시

### 공유와 네트워크 접근

- 공유 링크의 만료, 암호, 다운로드 횟수, 업로드 전용 요청
- 공유 전송 lease 및 fenced 완료 처리
- Samba와 Windows 네트워크 드라이브 구성을 위한 Compose 경계
- WebDAV PUT/COPY/MOVE, ETag·조건부 요청, 잠금, 스트리밍, 할당량 사전 예약

### 백업과 복구

- 증분 암호화 백업 데이터 구조
- AES-256-GCM envelope와 KEK 참조
- 백업 작업 lease/heartbeat/fence
- restore cutover journal, 충돌 잠금, 장애 복구, 명시적 finalize
- Docker Compose writer 중지·확인을 담당하는 maintenance controller 기반

### 미디어와 모바일

- 사진·동영상 갤러리와 미디어 인덱스
- ffmpeg 기반 제한된 JPEG 파생 파일 생성
- 소유자 범위 미디어 작업과 인증된 artifact 응답
- PWA manifest/service worker 및 API·인증 응답 캐시 제외
- 모바일 반응형 UI와 한 줄 내비게이션 레이블

### 작업자와 운영

- SQLite 작업 큐의 owner, lease expiry, monotonic fence, attempts, retry, terminal result
- media, archive_dedup, notification, backup 작업 경계
- 알림 설정은 비밀값 대신 환경변수 이름만 저장
- SMTP/Telegram/Discord/Webhook 계열을 위한 작업자 기반 구조
- Web Push는 실제 구현 전까지 미지원 capability로 처리
- ZIP/TAR 생성·압축 해제, 중복 탐지, XFS dedupe 안전 검사
- SMART 상태 수집을 호스트 권한 경계로 분리

## 주요 파일

- `server.py`: HTTP API, 인증, 사용자·파일·공유·업로드·미디어·감사·마이그레이션
- `nasctl.py`: 백업/복구, 작업자, 알림, 미디어, 압축, 중복 제거, 유지보수 제어기
- `webdav.py`: WebDAV 서버와 파일 작업 안전 경계
- `web/index.html`: 웹 애플리케이션 구조
- `web/app.css`: 반응형 디자인 시스템
- `web/app.js`: 웹 UI, PWA 업로드, 보안·관리·파일 기능
- `web/sw.js`: 정적 셸 전용 서비스 워커
- `compose.yaml`: 웹·WebDAV·Samba·작업자·유지보수 서비스
- `Dockerfile`: Python, cryptography, ffmpeg, Docker Compose CLI 런타임
- `test_server.py`, `test_nasctl.py`, `test_webdav.py`: 단위·통합·경쟁 조건 테스트

## 마지막 검증 증거

G024 변경 전 마지막 완전 검증 기록:

- `python3 -m py_compile ...`: 통과
- `python3 -m unittest test_server.py test_nasctl.py test_webdav.py`: 132개 통과, 환경 의존 테스트 2개 제외
- `docker compose config --quiet`: 통과 (`COMPOSE_PROJECT_NAME=shnas` 및 필수 테스트 환경변수 사용)

G024의 두 구현 작업자는 완료됐지만 이후 전체 검증 명령은 사용자 중단 요청으로 종료됐습니다. 따라서 현재 작업 트리는 다시 검증해야 합니다.

현재 작업 트리 재검증:

- `python3 -m py_compile ...`: 통과
- 명칭 변경·migration·TOTP 레거시 호환성 핵심 테스트: 통과
- 전체 unittest: 144개 중 6개 실패, 8개 오류. 남은 항목은 media DTO·index outbox·WebDAV 동작과 오래된 테스트 계약이며 최종 배포 승인 전 해결해야 합니다.

## 미완료·차단 항목

### G024

- 압축 작업에서 유지한 root FD와 terminal artifact DTO의 최종 통합 확인
- 재개 업로드의 사전 확정 목적지와 retained inode 게시 검증
- 공유 스트림의 O_NOFOLLOW FD 및 시간 기반 heartbeat 검증
- WebDAV PUT/MOVE의 no-replace·generation 경쟁 조건 검증
- 압축 해제 할당량과 barrier/crash 테스트 최종 확인

### G025

- controller의 외부 Compose 프로젝트 권한 고정
- 최종 filesystem effect까지 descriptor identity 유지
- 감사 journal의 소스 identity 복구
- 느린 실제 소켓 공유 전송 lease 갱신

### G026

- 작업자 측 lazy DDL 완전 제거 확인
- 구형 notification_jobs 및 backup-worker 권한 경로 제거
- 실제 Compose controller와 live-writer 거부 통합 시험

### G027

- 휴지통 move/restore/purge 장애 복구 journal
- 엄격한 작업자 스키마·migration 검증
- 미디어 publish/serve parent-swap 테스트
- 실제 미디어 fixture 검증

### G028

- 청크 PUT과 상태 GET DTO 최종 일치
- 미디어 작업자의 artifact-only 쓰기 권한 검증
- 파생 파일 ID를 원본 content digest에 결합
- 업로드 revoke/finalize 경쟁 조건과 durable indexing outbox
- 인증된 실제 브라우저 자동화 증거

## 재개 방법

1. 현재 상태를 확인합니다.

```bash
gjc ultragoal status --json
```

2. 먼저 현재 작업 트리를 검증합니다.

```bash
python3 -m py_compile server.py nasctl.py webdav.py test_server.py test_nasctl.py test_webdav.py
python3 -m unittest test_server.py test_nasctl.py test_webdav.py
COMPOSE_PROJECT_NAME=shnas docker compose config --quiet
```

3. 실패를 수정한 뒤 G024부터 원장의 순서대로 재개합니다.

```bash
gjc ultragoal complete-goals
```

4. 실제 배포 전에는 브라우저, 모바일, WebDAV, SMB, 백업·복구, 할당량, HTTPS, 롤백을 모두 다시 검증해야 합니다.

## 배포 주의사항

- 현재 상태를 운영 환경에 바로 배포하지 마세요.
- 운영 데이터베이스와 데이터 디렉터리를 먼저 백업하세요.
- `.env`의 bootstrap token, session secret, TOTP keyring, backup KEK, 알림 비밀값을 문서나 로그에 출력하지 마세요.
- `COMPOSE_PROJECT_NAME`을 명시하고 maintenance controller가 정확한 writer 컨테이너만 중지·확인하는지 검증하세요.
- 마이그레이션 전후의 SQLite 백업과 롤백 절차를 준비하세요.
