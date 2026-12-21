# CueThread 웹사이트

[공개 사이트](https://purpleeddy.github.io/cue-thread/)는 GitHub Pages에서 [gh-pages 브랜치](https://github.com/purpleeddy/cue-thread/tree/gh-pages)의 루트를 제공합니다. 사이트의 원본과 세 가지 시안은 이 폴더에서 관리합니다. 앱의 네이티브 화면과 패키징 작업은 독립적입니다.

## 언어 선택

공개 사이트의 기본 주소는 처음 방문할 때 브라우저 언어가 한국어이면 한국어로, 그 외에는 영어로 열립니다. 상단에서 언어를 바꾸면 현재 섹션을 유지하고 선택을 이 브라우저에 저장합니다. [한국어](https://purpleeddy.github.io/cue-thread/index.html)와 [English](https://purpleeddy.github.io/cue-thread/en.html) 주소로 직접 들어가면 저장된 선택과 관계없이 해당 언어로 열립니다.

본문은 `src/copy.mjs`, 재생 화면과 버전 안내는 `src/labels.mjs`, 짧은 화면 문구와 메타데이터는 `src/pages.mjs`에서 관리합니다. 사용 예시의 번역 언어를 바꿔도 사이트 언어는 유지됩니다. 메인 문구를 바꿀 때는 두 언어의 링크 미리보기 이미지도 확인하세요.

## 개발과 확인

저장소를 내려받은 뒤 이 디렉터리에서 실행합니다. Node.js 26과 npm 11에서 검증했습니다.

```sh
npm ci
npm run dev -- --host 127.0.0.1 --port 5186
```

- [첫 화면](http://127.0.0.1:5186/)은 Signal입니다.
- [시안 비교](http://127.0.0.1:5186/compare.html)에서 데스크톱과 모바일 미리보기를 바꾸고 세 페이지를 각각 열 수 있습니다. 전체 화면 캡처는 로컬 검토용으로만 관리합니다.
- `npm test`는 타입 검사, 공개용 빌드, 다운로드 링크와 로컬 리소스 검사까지 실행합니다. `npm run preview`로 공개 빌드를 확인할 수 있습니다.
- `npm run concepts`는 원본 시안과 비교 화면까지 포함하는 로컬 검토용 빌드를 `concepts/`에 만듭니다.

페이지 구성은 `src/pages.mjs`, 자막 예문은 `src/examples.mjs`, Three.js 효과는 `src/threads.ts`에 있습니다. Vite가 각 HTML 진입점에 완성된 마크업을 넣습니다. `prepare.mjs`는 저장소에서 앱 로고, 아바타, 가이드 이미지와 25초 영상을 복사하고 라이선스 고지를 작성합니다.

## 다시 배포할 때

공개 파일은 `npm test`로 만든 `dist/`의 내용만 사용합니다. 앱의 릴리스를 만드는 과정과 분리하기 위해 기존 gh-pages 브랜치를 별도 경로에 체크아웃해 변경 내역을 검토합니다. 기본 브랜치 변경만으로는 사이트가 갱신되지 않습니다.

```sh
npm test
site_dir="$(mktemp -d)"
git clone --branch gh-pages --single-branch https://github.com/purpleeddy/cue-thread.git "$site_dir"
rsync -ani --delete --exclude=.git dist/ "$site_dir/"
```

예상한 정적 파일만 바뀌는지 확인한 뒤 같은 셸에서 아래 단계를 진행합니다.

```sh
rsync -a --delete --exclude=.git dist/ "$site_dir/"
git -C "$site_dir" add --all
git -C "$site_dir" diff --cached --stat
git -C "$site_dir" commit -m "Update CueThread website"
git -C "$site_dir" push origin HEAD:gh-pages
```

배포가 끝나면 실제 주소에서 자막 예시, 영상 재생, 다운로드 버튼을 점검합니다. 다운로드 경로는 GitHub 최신 릴리스를 가리키므로 파일명이 같으면 새 버전마다 사이트를 다시 빌드할 필요가 없습니다.

## 이미지와 라이선스

공개 사이트의 파형 대체 이미지와 공유 이미지는 직접 렌더링한 Signal 화면을 사용합니다. [공개 회의 영상 출처와 편집 내역](../docs/third-party-notices.md#회의-영상)은 저장소 문서에 있습니다. 영상과 해당 장면을 담은 캡처는 CC BY-SA 4.0 조건을 따릅니다. 로컬 전용 Paper와 Studio의 그림은 [생성 기록](./ART.md)에 정리했습니다.

## 최신 버전 표시

방문자의 브라우저가 GitHub 공개 API에서 최신 정식 릴리스 태그를 조회해 첫 화면과 다운로드 영역에 표시합니다. 페이지를 다시 열거나, 마지막 조회에서 1분 이상 지난 뒤 탭으로 복귀하거나 다운로드 영역에 진입하면 다시 확인합니다. 조회 요청에는 인증 정보와 리퍼러를 보내지 않습니다. GitHub의 캐시로 새 버전 표시가 잠시 지연될 수 있습니다.

조회가 실패하거나 태그가 프로젝트의 `v숫자.숫자.숫자` 형식과 다르면 번호를 숨깁니다. 설치 파일과 SHA-256은 버전 조회 결과와 독립적으로 GitHub의 `releases/latest/download/` 경로를 사용합니다.

Mac용 0.1.2의 양방향 번역 예시는 정식 릴리스가 v0.1.2 이상으로 확인되면 미리보기 표시를 해제합니다. 버전을 확인할 수 없을 때는 미리보기로 표시합니다. 예시는 미리 작성한 자막을 사용하며 실제 회의 영상은 영어에서 한국어로 번역한 별도 자료입니다.

## 실험실

[Codex Live 안내](https://purpleeddy.github.io/cue-thread/#labs)는 Mac 개인용 빌드에서만 사용할 수 있는 기능을 소개합니다. 정식 릴리스 번호와 별개로 표시합니다. 페이지의 자막은 고정 예시이며 브라우저에서 오디오를 수집하거나 전송하지 않습니다. 설정과 전송 범위는 [개인용 CLI 번역 실험](../docs/build.md#개인용-cli-번역-실험)을 기준으로 확인하세요.
