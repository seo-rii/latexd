# Milestone Breakdown

이 문서는 너무 큰 milestone이던 `M11`, `M12`를 실제 완료 기준에 맞춰 `M11.x`, `M12.x`로 나눈 현재 기준표다.

기준 문서:
- [`README.md`](./README.md)
- [`PROGRESS.md`](./PROGRESS.md)
- [`docs/m12-checklist.md`](./docs/m12-checklist.md)
- [`docs/work-backlog.md`](./docs/work-backlog.md)
- [`docs/renderer-session-plan.md`](./docs/renderer-session-plan.md)
- [`docs/real-rendering-plan.md`](./docs/real-rendering-plan.md)
- [`docs/vm-semantic-foundation-plan.md`](./docs/vm-semantic-foundation-plan.md)
- [`docs/math-rendering-plan.md`](./docs/math-rendering-plan.md)

## Status Snapshot

### 2026-12-29 TeX 호환 엔진

결정과 측정값은 [실행 코어 ADR](./docs/adr-execution-core.md)에 있다. 아래의 `새 경로`는
`crates/tex-engine`을 쓰는 데몬(`--compiler-bin engine`)과 뷰어(`?compiler=engine`)이고,
`기존 경로`는 여전히 기본값인 `tex-vm`과 `tex-layout`이다.

구현한 범위:

- TeX82를 공개된 프로그램에서, e-TeX와 pdfTeX 동작을 매뉴얼과 외부 관찰에서 독립적으로
  구현했다. 설치된 LaTeX 커널, 클래스와 패키지를 그대로 실행하며 대체 shim이 없다.
- 글꼴을 포함한 PDF 출력, 그림과 PDF 삽입, 링크와 책갈피, 미세 조판을 지원한다.
- 쪽 경계의 스냅샷에서 이어서 조판한다. 상태가 이전 실행과 다시 같아지면 그 뒤의 쪽을
  조판하지 않고 쓴다. 비교하는 상태는 필드별로 나열돼 있어서 새 필드를 빠뜨리면
  컴파일되지 않는다.
- `crates/tex-bibtex`가 두 실행 사이에 참고문헌을 만든다. BibTeX 프로그램이 필요 없다.
- 데몬과 브라우저의 새 경로에서 `tex-index`가 색인과 용어집을 만든다. 브라우저는
  프로젝트와 번들에 들어 있는 PK 비트맵 글꼴을 읽는다. PK가 없으면 같은 해상도의 GF를
  메모리에서 PK로 변환한다. 번들 준비 때 `--metafont 이름.DPI`로 원하는 해상도를 지정할 수 있다.
  완성된 글꼴이 없으면 프로젝트의 [`.mf` 원본](./web/apps/viewer/README.md)에서
  TFM과 요청 해상도의 PK를 만든다. 같은 치수로 윤곽만 편집해도 미리보기를 갱신한다.
  최상위 `def` 문장 매크로와 식 하나로 구성한 `vardef`에 숫자나 좌표쌍을 `expr` 인자로
  전달할 수 있다. 열린 곡선과 닫힌 곡선에 `tension`으로 양쪽 장력을 지정할 수 있다. 곡선 채우기에
  `autorounding`을 적용하며, 장치를 기준으로 한 윤곽 반올림은 근사값이다.
- `latexd`를 `--features xelatex`로 빌드한 뒤 `--compiler-bin engine`을 지정하면
  최상위 원고 첫머리의 `% !TEX program = xelatex`로 XeLaTeX를 선택할 수 있다.
  `xetex`도 같은 LaTeX 포맷을 선택한다. 일반 빌드와 브라우저의 기본값은 유지했다.
- 데몬은 쪽별 PDF, 원문 위치와 진단을 내보내고 뷰어는 보이는 쪽을 캔버스에 그린다.
  브라우저 빌드는 같은 엔진을 작업자에서 실행한다.

검증:

- TRIP 시험과 pdfTeX 비교용 프로그램 83개(DVI와 PDF 각각), XeTeX 비교용 프로그램
  12개가 통과했다. `feynmf`를 추가한 TeX Live 2023에서
  공개 논문 100편을 다시 비교했다. `abdb2465`와 검사 도구 `d5bbb58`에서 참조 프로그램이 출력한
  89편 2,914쪽이 모두 비교를 통과했다. 양쪽에서 실패한 논문은 9편이고 참조 프로그램만 실패한 논문은 2편이다.
  편집 가능한 93편의 279건이 처음부터 조판한 결과와 같았다. 로그는 80편, 보조 파일은 89편이 일치했다.
- `8a8f37a6`과 검사 도구 `b787c10c`에서 고정 100편 중 88편 2,881쪽,
  별도 30편 중 24편 438쪽이 페이지 비교를 통과했다. 편집 279건과 87건이 각각
  처음부터 조판한 결과와 같다. 로그와 보조 파일의 차이는 ADR에 따로 기록했다.
- XeTeX plain, OT1, 기본 TU, `fontspec`, `unicode-math` 예제는 포맷을 저장하고 다시 읽은 뒤
  각각 2쪽의 XDV 바이트까지 같다. 그림 삽입과 직접 PDF 출력은 별도로 검증했다.
- `989244c6`에서 8비트 조판의 명령 수는 21비트 문자 도입 전보다 세 예제에서 각각
  −2.24%, −1.61%, +1.02% 변했다. 같은 입력과 보조 파일을 쓴 이전 빌드와 세 PDF와 로그가 바이트 단위로 일치했다.
- 브라우저의 METAFONT 검사는 300·600·720·1200dpi에서 글꼴 48개, 글리프 696개의
  TFM 바이트와 PK 해독 결과가 설치된 `mf`와 일치했다. 접선 방향과 `curl`, `suffix`·`text`
  인자와 매크로 안에서 식을 다시 정의하는 예제를 포함한다. 장력을 바꾼 아치 84개로 반올림을
  조정한 실험에서는 일치한 글리프가 50개에서 78개로 늘었고 6개는 차이가 남았다.
  추가 아치 200개 중 169개와 닫힌 곡선 200개 중 190개가 일치했다. 추가 아치 중 21개는
  앞의 실험과 조건이 겹친다.
- BibTeX는 설치된 스타일 325개와 말뭉치의 참고문헌 70개에서 원래 프로그램과 같다.
- MakeIndex 2.17이 완료한 4,983건이 저장된 참조 출력과 일치했다. 이전에 달랐던 97건도
  별도 재실행에서 일치했다. 전체를 두 번 다시 비교했을 때는 각각 4,982건이 일치했다.
  278번과 4354번의 참조 출력 변동과 미완료 17건은 [색인 기록](./docs/engine-notes/index.md)에 남겼다.
- 선택 기능 `luatex`로 `plain.tex`와 설치된 `luatex.ini`를 각각 저장하고 새 프로세스에서 읽었다.
  프로젝트의 외부 모듈, `ltluatex.tex`와 `expl3.lua`를 포함한 14개 문서 19쪽에서 참조 LuaTeX와
  쪽 크기·렌더링, 텍스트, 파일 쓰기, 지정한 로그 항목이 일치했다. 별도 DVI 188바이트도 일치했다.
  설치된 `lualatex.ini`도 저장·복원하고 `article` 한 쪽을 조판했다. 참조 LuaHBTeX와 본문,
  쪽 번호, 용지 크기와 잉크 위치 검사가 일치했다. 기본 실행 한도에서는 커널이
  OT1으로 전환했다. 참조 출력과 글꼴 형식이 다르고, 50dpi에서 회색값이 15픽셀 달랐다.
  외부 모듈·수식·교차 참조가 있는 두 쪽 문서도 두 번 조판했다. 두 쪽 모두 같은 렌더링
  검사를 통과했고 두 번째 실행 뒤 `.aux` 파일은 바이트까지 같았다.
- `--lua-large-modules`로 설치된 `luaotfload`와 `lualibs`를 읽어 실제 요청 파서를 실행했다.
  `file:`, `name:`, 대괄호 경로의 조회 방식과 기능 옵션이 LuaTeX와 일치했다.
  설치된 `lua-uni-case`로 글꼴 이름과 그리스어 시그마의 대소문자 정규화 결과도 대조했다.
  LuaLaTeX 포맷을 같은 옵션으로 복원하면 설치된 모듈이 초기화된다. LuaHBTeX와
  글꼴 콜백 4개 등록 및 파일 요청 해석을 대조했다. 이 모드에서 기본 OpenType 글꼴을
  자동 선택하는 `article` 조판은 아직 실패한다. `font.read_tfm`으로 기존 글꼴 번호를 바꾸지 않고 치수를 읽을 수 있다.
  `pre_linebreak_filter`와 `hpack_filter`는 노드 목록을 읽고 커닝 폭과 벌점을 바꿀 수 있다.
  `define_font`는 이미 불러온 글꼴 번호나 요청한 TFM과 치수가 같은 표를 반환할 수 있다.
  설치된 콜백을 통해 `cmr10`을 12pt로 선택한 뒤 글자 A의 폭과 높이, 전각 폭을 대조했다.
  `hpack_filter`가 적용된 `AV office` 상자도 LuaHBTeX와 같은 3,102,043sp였다.
  `pre_linebreak_filter`를 거친 문단도 줄 수 3, 높이 1,638,399sp, 깊이 0으로 일치했다.
  `opentype`과 `--lua-large-modules`를 함께 켜면 `io.open`이 1MiB 이하의
  OpenType·TrueType 글꼴을 읽을 수 있다. 위 문단을 조판한 다음 설치된 `define_font`에
  Latin Modern OpenType 파일을 요청했다. 문자 표 821개 항목과 글리프 4개의 번호·치수가
  LuaHBTeX와 일치했다. Lua 표를 순회하면서 기존 값을 바꿀 때 항목을 건너뛰던
  문제를 수정했다. 새 프로세스에서 첫 `\font` 요청으로 같은 파일을 지정하자
  설치된 로더가 반환한 글꼴 표를 등록하고 PDF까지 오류 없이 출력했다.
  Latin Modern Roman 10 pt의 일반 794자와 전용 27자 모두 LuaHBTeX와 글리프 번호,
  폭, 높이, 깊이가 같다. `AV ffi Café` 상자의 폭·높이·깊이도 각각 3,185,050sp,
  469,238sp, 14,418sp로 같았다. PDF의 포함 글꼴과 추출한 유니코드 텍스트가
  일치했다. 이 상자만 출력한 PDF는 50·96·150·300dpi에서 다른 픽셀이 0개였다.
  첫 요청으로 `define_font`를 직접 실행해도 821개 항목 모두 일치했다.
  글꼴 데이터베이스를 통한 기본 글꼴 자동 선택은 남아 있다.
- `luatex,opentype`을 함께 켜고 `file:`과 `name:`으로 Latin Modern을 지정한 한 쪽을
  LuaHBTeX와 비교했다. 글자 치수·글리프 번호, 포함된 글꼴과 유니코드 텍스트가 일치했다.
  50·96·150·300dpi에서 다른 픽셀은 0개였다. 명시적 글꼴 지정은 엔진의 조판기를 사용한다.
- `\pdfcopyfont`로 기존 글꼴을 지역 복사하고 뒤쪽 글꼴 번호가 유지되는 경우
  18쪽짜리 편집 시험에서 15쪽을 재사용했다. 새 파일을 불러오는 `\font`와는 조건이 다르다.

| 단계 | 새 경로 | 기존 경로 |
| --- | --- | --- |
| M13.3~M13.5 | TeX의 Eqtb, save stack, 입력과 확장 | 아래 단계별 기록에서 이어짐 |
| M13.6 | 스캐너가 없음 | 스캐너 의존이 남음 |
| M13.7, M14.I1, M14.I2 | 쪽 경계 스냅샷, 상주 세션, 뒤쪽 재사용 | 프리앰블 재사용만 |
| M13.8, M15 | 실제 클래스의 상자와 출력 루틴 | 클래스별 근사 |
| M14.0~M14.3 | TFM/VF, 수식 목록, AMS 패키지 | 일부 구조만 |
| M14.4 OpenType/Unicode 수식 | XeLaTeX 포맷, OpenType 단어와 글꼴 질의, 문자 클래스 사이의 명령 삽입, XDV·PDF, 수식 글꼴군 256개, 큰 괄호·근호·악센트 조립, 첨자 모서리 커닝과 한중일 줄바꿈 규칙. 전체 수식 배치는 진행 중이다 | 없음 |
| Biber, 색인 프로그램 | 데몬은 설치된 Biber를 쓴다. 브라우저는 표준 숫자식 `biblatex` 3.19~3.21과 여러 로컬 `.bib` 및 구역별 `refsection`, `refcontext`의 `none`과 `nty` 정렬을 제한적으로 지원한다. 새 경로의 데몬과 브라우저는 `crates/tex-index`로 색인을 만든다 | 해당 없음 |

기본값은 바꾸지 않았다. 새 경로에는 TeX 파일이 필요하고 브라우저에는 두 번째 WASM
파일이 추가된다. 전환 여부와 브라우저 크기 예산은 ADR의 5번 조건으로 남아 있다. 전환을
승인하면 `Direct Commit Order`의 11~16번은 기존 경로를 유지할 때만 필요하다. 그 전에는
기존 경로의 새 의미를 스캐너나 shim으로 늘리지 않는다.

남은 일:

자세한 상태, 측정한 규칙과 우선순위는 [엔진 노트](./docs/engine-notes/README.md)에 있다.

- M14.4에서 추가 언어별 줄바꿈 규칙과 사전, 방향이 섞인 문단, 글꼴 변형과 기기별 수식 위치 보정
- 브라우저의 추가 참고문헌 양식과 정렬, METAFONT의 연립 방정식과 곡선 및 펜 윤곽 보정
- [LuaTeX 프로필](./docs/engine-notes/luatex.md)의 `luaotfload` 글꼴 데이터베이스와 Lua 글꼴 정의, OpenType 기본 글꼴 자동 선택, 추가 모듈 API, 목록 교체와 추가 문단 콜백
- 색인 명령 처리 범위 확대, 다른 로캘과 실제 스타일을 사용한 대형 색인 성능 검증
- 새 글꼴 파일을 처음 쓰는 편집 이후 페이지 재사용, 양쪽 모두 출력하지 못한 9편의 비교
- 가상 글꼴의 공백과 드문 PDF 동작은 [엔진 노트](./docs/engine-notes/pdftex.md)에 기록했다

### 추가 검증

- 뷰어 `63bfbaa9`와 검사 도구 `a2ac5ea`를 사용해 Chromium 145에서 기존 브라우저 경로를
  검증했다. 고정 100편 모두 자동으로 열리고 PDF 다운로드까지 통과했다. 4,160쪽의 미리보기와
  PDF 크기의 최대 오차는 0.000015pt였다. 표본 300쪽에서 내용 표시를 확인했다.
  처리되지 않은 페이지 오류는 없었다. 99편에서 컴파일러 진단 223,513건이 나왔다.
- 이전 실패 29건을 별도로 다시 실행했다. 29건 모두 통과했고 2,026쪽의 크기, PDF 바이트 수,
  표본 표시와 진단 수가 전체 실행의 해당 결과와 일치했다.
- `1412.6980`은 편집 10번을 적용했다. 초기 상태를 포함한 11개 상태에서 미리보기와
  내보낸 PDF를 각각 160쪽 비교했다. 모두 유사도 검사를 통과했다.
- 브라우저의 숫자식 참고문헌은 구역별 자료 파일, 번호와 인용 순서를 처리한다.
  `biblatex` 3.19~3.21과 Biber 2.19~2.21을 쓴 42건에서 텍스트와 120dpi 이미지가 일치했다.
- 위의 프로젝트 `.mf` 비교와 별도로 2픽셀 원형 펜으로 그린 아치는
  600dpi의 10×8 영역에서 4픽셀이 달랐다. `..`와 `..cycle`의 제어점을 자동으로 계산한다.
  접선 방향과 `curl`을 지정한 합성 경로 16개는 `mf`의 제어점으로 만든 경로와
  분할점 수가 같았고, 좌표별 차이는 0.0003픽셀 미만이었다.
  별도 비교한 곡선 획 14건 중 8건, 닫힌 곡선 채우기 6건 중 3건에서 픽셀 차이가 남았다.
- 브라우저용 GF 변환기와 설치된 `gftopk`의 결과를 36개 글꼴에서 비교했다. 4,058개 글리프의
  위치, 크기와 픽셀이 일치했다. Chromium에서 미리보기와 Type 3 글꼴이 포함된 PDF도 확인했다.
  선택형 엔진을 다시 빌드해 브라우저 시험 9건을 통과했다. gzip 크기는
  1,092,597바이트로 예산 1,100,000바이트 이내다.

### 2026-12-29 브라우저 PDF 포함

- `1412.6980v9`는 본문 대신 `\includepdf[pages=1-last]`로 15쪽을 가져온다.
  브라우저에서도 VM이 실제로 실행한 명령을 기준으로 프로젝트 안의 PDF를 읽는다.
  네이티브와 브라우저가 같은 범위 해석기를 쓰며, 전체 쪽 그림 위에 쪽 번호를 덧그리지 않는다.
- PDF 모드 레지스터 `\pdfoutput`의 기본값은 1이다. 내장 명령은 `\count249`와
  값을 공유한다. `\newcount`는 해당 슬롯을 건너뛴다. 그룹 안의 값과 복원 후의
  분기 선택을 검증한다. 기존 프리앰블을 다시 만들도록 체크포인트 epoch을 18로 올렸다.
- `bioinfo`의 기존 crop 설정과 EPS 그림을 쓰는 `elsarticle`의 A4 출력은
  PostScript의 정수 크기 용지를 사용한다. 본문 폭과 줄바꿈은 기존 A4 치수를
  유지한다. 명시한 PDF 드라이버나 패키지 용지 설정이 우선한다.
- 기본 웹 화면에는 PDF 변환기를 싣지 않는다. 필요한 경우에만 같은 사이트의
  PDFium을 작업자에서 불러와 144 dpi로 그린다. 편집 전후의 화면과 내려받은 PDF를
  원문 쪽과 각각 비교한다. 자세한 한도와 미지원 기능은
  [뷰어 설명](./web/apps/viewer/README.md#included-pdf-pages)에 정리했다.
- 이 검사는 PDF를 통째로 불러오는 문서의 쪽 순서와 시각적 일치도를 검증한다.
  일반 논문의 TeX 조판 일치도와 VM 상태 재사용은 별도 과제로 유지한다.

#### 조건 분기와 느린 편집의 후속 수정

- 실행 중인 조건문에서 `\expandafter`가 `\else` 또는 `\fi`를 먼저 확장할 때
  해당 분기를 처리한 다음 지연한 토큰을 다시 넣는다. 별칭과 지역 재정의를
  구분한다. 이전 분기에서 선택한 정의가 남지 않도록 체크포인트 epoch을 19로 올렸다.
- 브라우저의 컴파일 제한은 120초이다. 30초가 넘는 컴파일도 성공한 뒤 실제로
  변경된 쪽이 보이면 전체 시간을 기록한다. 화면 표시 대기는 커밋 시점부터
  30초로 제한한다. 취소되거나 실패한 편집은 통계에 넣지 않는다.

#### 실문서 검증 결과

- [배포 빌드](https://github.com/seo-rii/latexd/commit/dec2ef20b7a72c4f8c32353af7a084432b1da752)에서
  100개 원고가 시작 파일을 자동 선택했다. 4,108쪽 전체에서 컴파일러가 보고한
  치수와 SVG 및 내려받은 PDF의 치수 차이는 최대 0.000015포인트였다.
- `1412.6980v9`에서 첫 15쪽을 확인하고 키보드로 14쪽과 15쪽을 번갈아
  10회 선택했다. 초기 화면을 포함한 미리보기 160쪽과 내려받은 PDF 160쪽이
  모두 원문 쪽 순서와 시각적 비교 기준을 통과했다. 푸시할 때에는 두 번 연속
  편집하고 모든 쪽을 비교한다.
- 같은 100건의 네이티브 기본 판정에서 이전의 첫 쪽 크기 오류 두 건이 해소됐다.
  원본과 전체 쪽 수가 같은 문서는 네이티브 4건, 브라우저 10건이다.
  [판정 기준 및 재현 명령](https://github.com/seo-rii/latexd-tests/blob/306af540595e8a7135854cbbcfac8e7986d15f62/README.md#deployment-verification-on-latexd-dec2ef20)은
  편집과 원본 대조 결과를 구분한다.

### 2026-12-28 미리보기와 검증

현재 단계별 구현과 남은 검증 조건은 [미리보기 계획](./docs/math-rendering-plan.md#review-acceptance-status)에 정리했다.

- 내부 미리보기는 게시된 직전 리비전의 호환되는 프리앰블을 재사용한다.
  `\openin`으로 진입 파일을 별도로 읽은 경우에는 다시 실행한다.
  프리앰블에서 읽은 다른 파일은 복원 후에도 변경을 추적한다.
  프로젝트 안의 링크와 실제 대상 중 어느 경로에서 변경이 관측돼도 읽은
  파일을 다시 확인한다. 내용이 같아도 링크 대상이 바뀌면 다시 빌드한다.
- 외부 PDF는 캡처된 소스와 SyncTeX 기록으로 페이지를 찾는다.
  웹 뷰어는 페이지 위치만 달라진 경우를 새 내용의 표시 시간에서 제외한다.
- 같은 내용을 그리는 페이지가 이동해도 렌더러가 기존 타일을 재사용한다.
  내부 Ghostscript 경로의 지원되는 글자와 선은 다른 타일만 바뀐 경우에도
  재사용한다. 이미지나 지원하지 않는 변환이 있으면 페이지 전체를 확인한다.
  웹 뷰어는 소스 위치까지 동일한 페이지의 디코딩 결과를 재사용한다.
- 체크포인트 호환성 검사는 구버전 저장본의 읽기와 실행 재개를 따로 검증한다.
  `00c8ee3`에서 만든 저장본은 현재도 읽을 수 있지만 실행 재개에는 사용하지 않는다.
  수식 간격 상태의 식별값이 일치할 때만 프리앰블을 선택한다.
- 실행하지 않을 조건 분기 안의 `\let` 별칭과 `\loop`의 `\repeat`를 처리한다.
  이전 판독기가 본문까지 건너뛴 상태를 복원하지 않도록 체크포인트 epoch을 8로 올렸다.
- 다중 파일 입력은 VM 실행 묶음마다 저장할 이벤트와 소스 위치 항목을 누적
  250,000개로 제한한다. 한도 이후에도 소스 경계와 출력은 유지하며 다음 실행
  묶음에서 다시 저장한다. 보조 파일이 수렴하지 않은 중간 빌드는 즉시 해제한다.
- 매크로 종료 표시는 다음 인수를 읽을 때 건너뛰고 현재 명령의 출처를 기록한 뒤
  처리한다. 본문이 이전 매크로에 잘못 연결돼 중복되던 상태를 버리도록 현재
  당시 체크포인트 epoch을 9로 올렸다.
- 문서 클래스가 있는 경우 `\AtBeginDocument`에 등록한 명령을 본문 시작에
  한 번 실행한다. 복원 전후에 같은 순서를 보장하도록 epoch을 10으로 올렸다.
  JHEP3의 제목·저자·초록을 본문 앞에 출력하고 조판 영역과 출력 용지를 구분한다.
- 내장 `article`의 섹션과 수식 번호는 실제로 실행한 명령에서 증가한다.
  `\numberwithin`으로 등록한 초기화 관계와 `\renewcommand`로 바꾼 번호
  형식을 복원한다. 이전에 저장한 카운터 상태를 배제하도록 epoch을 11로 올렸다.
- 문서 클래스와 단 설정은 VM에서 실행한 명령으로 결정한다. 클래스에 전달한
  옵션과 별칭을 반영하고, 이전 방식으로 저장한 상태를 걸러내도록 epoch을 12로
  올렸다. 본문을 시작한 뒤 단이 바뀌면 앞의 쪽과 대기 중인 그림을 먼저
  출력하고 새 쪽을 시작한다. 쪽 번호와 레이블 위치는 문서 전체에서 추적한다.
- 저장된 입력을 복원할 때 원본 파일을 읽을 수 없거나 읽기 위치가 더 이상
  유효하지 않으면 해당 위치에서 재개하지 않는다. 본문 조각을 재생할 때도
  UTF-8 문자 중간이나 파일 끝을 넘어선 시작 위치를 거부한다.
- 참조 번호를 치환한 문서는 실제 실행한 입력으로 쪽별 체크포인트를 만든다.
  보조 파일이 수렴한 뒤 선택적으로 재생한 결과는 출력, 이벤트, 진단까지
  일치할 때만 채택한다. 위치가 유효하지 않거나 결과가 다르면 수렴한 빌드를
  유지하고 재사용하지 않은 이유를 기록한다. 이벤트는 렌더러가 다시 매기는
  순번만 제외하고 순서, 내용, 출처와 나머지 메타데이터를 비교한다.
- 내장 `xpatch`는 명령을 고칠 수 없으면 대상과 대체 코드, 성공 분기를
  실행하지 않고 실패 분기만 처리한다. 문서 시작 훅에서 패치 인수가 본문에
  섞인 상태를 다시 사용하지 않도록 체크포인트 epoch을 13으로 올렸다.
- 내장 `article`에서 부동체 비율과 일부 수학 명령을 재정의할 수 있다.
  정리의 독립 번호, 공유 번호와 상위 번호에 따른 초기화 규칙을 복원한다.
  `algorithmic`의 입력·출력·주석 문구는 패키지를 불러온 뒤 바꿀 수 있다.
  이전 프리앰블을 다시 쓰지 않도록 체크포인트 epoch을 14로 올렸다.
- 클래스의 글자 크기 선언은 명령 이름을 인수로 받는다. 브라우저에서도
  해당 인수를 소비해 선언한 명령이 자기 자신을 호출하지 않도록 했다.
  `fancyhdr`와 `todonotes`의 명령은 해당 패키지를 불러올 때만 등록한다.
  이전 프리앰블을 재사용하지 않도록 체크포인트 epoch을 15로 올렸다.
- Elsevier 계열은 `frontmatter`에서 제목을 받으면 초록이나 핵심어 앞 또는
  표제부 끝에서 한 번만 출력한다. 명시적인 `\maketitle`과 복원 경계가 겹쳐도
  중복하지 않는다. `acmart`에서 저자 약칭과 저작권 각주를 바꿀 수 있고, `soul`을
  불러오지 않은 문서는 `\hl`을 직접 정의할 수 있다. 체크포인트 epoch을 16으로 올렸다.
- 내장 `anysize`의 `\marginsize`는 확장 후 네 여백이 모두 유효할 때 적용한다.
  비대칭 여백이 있는 본문은 지정한 폭으로 줄을 나눈다. `elsart`, `elsarticle`의
  저널 모델과 `bioinfo`의 기본 용지 및 본문 배치를 추가했다.
- 웹 배포판은 압축된 WASI를 미리 불러온다. 오류로 작업자를 재시작할 때
  같은 모듈을 재사용한다. 각 빌드의 VM 상태는 여전히 독립적이다.
- 브라우저에서 폴더를 열면 문서 선언과 본문 시작 위치로 시작 파일을 추정한다.
  여러 TeX 파일 중 `Compile from`에서 시작 파일을 바꿀 수 있고, 포함된
  파일로 편집 대상을 바꿔도 이전 시작 파일로 빌드한다.
- 논문 비교는 고유한 인접 단어 쌍으로 순서가 맞는 쪽을 찾아 쪽 이동과
  누락을 따로 집계한다. 통과 여부는 기존 쪽 번호 기준으로 판정한다.
- 패키지 조판 설정은 VM이 처음으로 실행하는 패키지 요청에서 결정한다.
  매크로와 별칭을 통한 호출을 처리하며 실행하지 않은 분기는 적용하지 않는다.
  ACL 2023은 A4 2단, A&A는 고정 본문 영역을 사용한다. REVTeX 4 계열의
  `reprint`는 `preprint`나 `onecolumn`을 지정하지 않으면 2단으로 조판한다.
- 매크로 실행으로 추가되는 이벤트는 파일과 소스 위치에 따라 순서를 먼저 정한 뒤
  한 번에 재배열한다. 대형 문서에서 이벤트마다 뒤쪽 데이터 전체를 옮기던 비용을
  줄였다. 파일 전환과 역방향 탐색이 반복되는 경우에는 앞부분을 다시 탐색한다.
- 합성 문서에서 편집 1,000회와 최초 빌드를 비교했다. 정상 결과 938건이 독립
  빌드와 일치했고 의도한 실패 63건에서 마지막 정상 결과를 유지했다. 정리 후
  복구 검사 1,001건이 통과했다. 실제 논문의 편집 지연 목표는 계속 검증 중이다.
- [엔진 비교](./docs/adr-native-pdftex-preamble-checkpoint.md)에서 확인한
  복원 불일치 때문에 네이티브 포맷 복원을 실서비스에 적용하지 않는다.
  비교 도구는 이전 PDF나 누락된 페이지를 성공으로 세지 않으며 픽셀과 파일
  변경의 차이를 구분한다. 코퍼스 보고서는 최초 실행과 재검사를 모두 보존한다.
  대표 논문 비교, 일반적인 VM 상태 수렴과 브라우저 세션 지속성은 추가 검증이 필요하다.

- 체크포인트 epoch 17부터 내장 클래스에서 추가한 카운터와 패키지 명령을
  복원한다. 이전 프리앰블은 새로 빌드한다. `\documentstyle`의 클래스와
  `\@dblarg`의 묶인 인수, 참고문헌 수식의 이스케이프된 중괄호를 처리한다.
- 브라우저와 편집기는 UTF-8인 부분을 유지하고 잘못된 바이트만 Windows-1252로
  읽는다. 컴파일러가 복구한 파일과 바이트 수를 알린다. 실제 파일 읽기 오류와
  알 수 없는 명령의 재정의는 계속 빌드 오류로 보고한다.
- `latexd-tests`의 `run_browser_suite.py`는 입력 압축 파일과 WASI 모듈의
  해시를 확인하고 프로젝트마다 새 오프라인 Chromium 환경에서 실행한다.
  `main` 푸시 때 대표 10건에서 시작 파일 자동 선택과 새 리비전의 SVG·PDF 생성을 검사한다.
  전체 100건과 이전 실패 목록을 별도로 실행할 수 있다. 이 검사는 원본과의
  조판 일치도나 지연 시간 목표를 판정하지 않는다.
- 같은 우선순위의 완전한 문서가 여러 개이면 같은 경로와 파일명으로 생성된
  `.bbl`이 한 후보에만 있을 때 그 후보를 선택한다.
- 인용과 참조의 정렬 순서를 계산한 뒤 이벤트 배열을 한 번 재배치한다.
  같은 위치의 중복 항목과 여러 파일의 교차 입력, 대체 텍스트 제거 순서를
  기존 알고리즘과 512가지 조합에서 비교한다. 수식은 앞에서 일치한 항목을
  꺼낼 때 나머지를 이동하지 않는다. 표에 쓸 명령을 찾을 때는 선언 종류마다
  남은 원문 전체를 반복해서 검색하지 않는다.
- 브라우저는 16쪽을 넘는 문서에서 모든 쪽의 크기와 링크 목적지를 유지하고
  화면 주변과 포커스가 있는 쪽의 세부 내용만 그린다. 긴 문서 검사에서는
  처음·중간·마지막 쪽을 방문하고, 렌더러가 종료되면 해당 원고를 실패로 기록한다.
- SVG 내부 링크로 멀리 이동할 때 미리보기 안에서 확대율을 적용한 목적지로
  이동한다. 소스 위치 표시는 본문을 밀지 않는다. Windows 줄바꿈 파일에서
  원래 바이트 위치를 보존하고 편집기의 줄바꿈에 맞춰 선택 범위를 계산한다.
- 브라우저 검사는 WASI 외에 HTML·JS·CSS의 해시를 기록하고 재시작 시 확인한다.
  선택한 쪽 전체가 비어 있으면 실패한다. 별도 편집 검사에서 실제 원고의 글자를
  바꾼 뒤 각 리비전에서 새 글자가 보이고 표시 시간 표본이 있는지 검사한다.

### 이전 마일스톤 기록

- 기준 시점: `2026-08-12`
- 기준 commit: `c0c6c9e` (`docs: record overpic overlay suppression evidence`)
- `P0.3a` positioned Type1 outline sub-slice는 `2c2b2db`에 구현됐고 focused
  verification은 green이다. `8cbea9d`는 build-time raw/gzip/Brotli 크기
  예산과 SHA-256 identity, 별도 fresh-process Node compile 표본을 재현하는
  WASI cost reporter를 추가했다. 이는 formula/table/image/link/multi-page
  visual 및 broader differential gate를 포함하는 umbrella `P0.3` 완료를
  뜻하지 않는다.
- `M11`: `M11.1`~`M11.4` 완료
- `M12`: `M12.1`~`M12.6` 완료
- 현재 집중 범위: `M13` 단일 VM 실행 의미와 실행 기반 event/IR/checkpoint

이후 `현재 구현`은 landed vertical slice만, `완료 조건`은 phase exit만
가리킨다. 뒤 단계의 slice가 일부 구현됐더라도 앞 단계 exit나 뒤 단계 전체
완료를 자동으로 뜻하지 않는다.

## M11 Split

### M11.1 Concrete Semantic Aux Artifacts

상태: `completed`

실제 기준:
- concrete `semantic.aux`가 revision마다 persisted된다.
- labels, citations, bibliography, TOC surface가 artifact로 round-trip 된다.

### M11.2 Semantic Equality And Backdating

상태: `completed`

실제 기준:
- semantic equality가 raw source equality와 분리돼 있다.
- semantic-equal rebuild는 backdating과 bounded rerun-to-fixpoint를 탄다.

### M11.3 Executed-Source Rewrite Surface

상태: `completed`

실제 기준:
- natbib/biblatex, theorem, float/list, reference surface가 executed source에 raw command를 남기지 않는다.

### M11.4 Replay, Checkpoints, Observability

상태: `completed`

실제 기준:
- semantic replay가 checkpoint/page reuse와 연결돼 있다.
- `build-meta.json`, `semantic-index.json`, executed-source snapshot으로 rerun/replay 판단을 관찰할 수 있다.

## M12 Split

### M12.1 Wrapper-Heavy Corpus Baseline

상태: `completed`

실제 기준:
- split preamble + wrapper-heavy `cls/sty/cfg/def` project shape가 regression corpus에 올라가 있다.
- local preamble/package/class/body failure-recovery chain이 corpus로 고정돼 있다.

### M12.2 Bibliography And Toolchain Realism

상태: `completed`

실제 기준:
- bibliography order/style/tool-version drift, semantically-equal `.bbl`, semantic-change `.bbl`, partial `.bbl` loss/recovery가 regression으로 고정돼 있다.
- natbib/biblatex bibliography surface가 larger family corpus에 올라가 있다.

### M12.3 Package Interaction And Semantic Artifact Tightening

상태: `completed`

실제 기준:
- wrapper package/class interaction, option propagation, semantic discovery drift가 regression으로 고정돼 있다.
- `semantic.aux`, `build-meta.json`, `semantic-index.json`이 representative large family에서 structured expectation을 가진다.

### M12.4 Failure, Recovery, Structured Expectations

상태: `completed`

실제 기준:
- success/backdating/change/failure/recovery가 one corpus harness에서 multi-revision으로 검증된다.
- failure path는 `FAIL-JSON-EXPECT.txt`, recovery path는 JSON metadata expectation까지 포함한다.

### M12.5 Renderer Session Hardening

상태: `completed`

실제 기준:
- actor-owned renderer session, attached revision retention, tile-native path, prewarm, warm-bucket retention, metrics/debug surface가 들어가 있다.

### M12.6 Sync And Editor Hardening

상태: `completed`

실제 기준:
- page-local source/output window, stable `item_id`, canonical `source_hash`, normalized geometry, richer `/api/open-source` payload가 들어가 있다.
- viewer는 stale selection clearing와 same-item re-anchoring을 지원한다.

## Direct Work Policy

이후 작업은 별도 PR 단계로 나누지 않는다. 현재 브랜치에서 다음 규칙으로
직접 진행한다.

- 실패/characterization 테스트를 먼저 추가한다.
- 기계적 파일 이동과 의미 변경을 같은 커밋에 섞지 않는다.
- 하나의 assignment class 또는 event family 단위로 구현하고 검증한다.
- focused test와 지정된 broader lane이 green일 때 conventional commit을 만든다.
- 현재 batch가 red인 상태에서 다음 단계로 넘어가지 않는다.
- 사용자 소유의 unrelated/untracked 파일은 staging하거나 커밋하지 않는다.

## M13: Single VM Execution Semantics

현재 최우선 목표는 수식 노드를 늘리는 것이 아니라 다음 관계를 참으로
만드는 것이다.

```text
SemanticDocumentIr에 존재하는 내용
==
VM이 실제로 실행하여 문서에 기여한 내용
```

상세 상태 모델, 직접 작업 순서, 테스트와 완료 조건은
[`docs/vm-semantic-foundation-plan.md`](./docs/vm-semantic-foundation-plan.md)
를 기준으로 한다.

### M13.0 Characterization

상태: `in progress`

현재 구현:
- local register scope, delimited macro, conditional event suppression,
  macro-generated event, runtime catcode, continuation replay
  characterization이 들어가 있다.
- unsafe continuation reuse는 보수적으로 차단하고 semantic event prefix를
  replay 결과의 authoritative prefix로 유지한다.
- structured diagnostic와 full snapshot equivalence 확대는 계속 진행한다.

- local register assignment
- delimited macro argument
- false conditional 안의 semantic event 억제
- macro-generated math/event
- runtime catcode
- snapshot/replay equivalence

현재 동작을 무조건 golden으로 승인하지 않고, 알려진 semantic divergence는
expected failure로 고정한 뒤 다음 batch에서 제거한다.
완전 continuation이 아닌 checkpoint는 필요한 상태가 명시적으로 비어
있음이 검증되지 않으면 재사용하지 않도록 보수 gate를 추가한다.

### M13.1 Mechanical VM Split

상태: `in progress`

현재 구현:
- command, input, Eqtb, SaveStack, snapshot, semantic family가 독립 module로
  이동했다.
- control-sequence root/current definition, visible lookup, group depth와
  snapshot layer 변환은 Eqtb/SaveStack이 소유한다. 기존
  `ControlSequenceScopes` module은 제거됐고 serialized `scopes` schema는
  Eqtb+restore history 투영으로 유지한다 (`775cc22`).
- `lib.rs`는 기준 working tree에서 약 52,200줄이며 source recovery,
  compatibility surface와 주요 execution/state path가 크게 남아 있다.
  따라서 module 파일의 존재를 mechanical facade exit로 보지 않는다.

- `tex-vm/src/lib.rs`를 facade로 축소한다.
- engine/input/mouth/expansion/macro/condition/eqtb/save-stack/assignment/
  snapshot/diagnostic/semantic-sink/source-recovery/compat 모듈로 이동한다.
- public API, serialized schema, event ordering, golden은 바꾸지 않는다.
- scanner는 `source_recovery`로, package/class shim은 `compat`로 격리한다.

완료 조건:
- 기존 behavior와 goldens 동일
- focused VM 및 standard workspace lane green
- 파일 이동 커밋에 semantic diff 없음

### M13.2 Scanner Quarantine And Event Identity

상태: `in progress`

현재 구현:
- 일반 scanner recovery event는 `ScannerRecovery`와 medium confidence를
  명시한다. `RawFallback`은 `Fallback`/fallback, diagnostic은 현재
  `Unknown`/low를 유지하는 characterization으로 고정했다.
- migrated family는 primitive/macro 실행 event로 scanner 결과를
  reconciliation한다.
- serialized `event_id`는 build-local `sequence`로 전환됐다.
- opaque `EventOrigin`과 private-field `EventBuildContext`가 새 write 경로의
  producer/confidence 조합을 검증한다 (`f06bcdf`). scanner helper와 executed
  list item/environment begin-end (`e8840b2`), inline citation/reference/label/link
  (`a9ae789`), loss-aware caption (`e4a5cdb`), heading (`943e580`)이
  `try_from_origin()`으로 이전됐다. active capture snapshot producer 검증은
  `6205f9d`, footnote, math, graphic 이전은 `c94664b`, `7edfd8b`, `75f0803`에
  landed했다. text capture snapshot producer 검증은 `1baa07b`, front matter와
  text 이전은 `5fa5a5c`, `081248e`에 landed했다. table snapshot/table 이전은
  `70090a6`, `a3562f7`, bibliography snapshot/projection-loss origin/typed 이전은
  `9fef0b7`, `9d122b0`, `69e75ea`에 landed했다. 임시 raw 호환 API였던
  `with_origin()`과 `new()`는 전체 call-site 분류 뒤 함께 제거됐다 (`0940368`).
  공개 Rust 호출자는 일반 event에 `try_from_origin()`, scanner 복구에
  `from_scanner_recovery()`, 필요하면 마지막에 `with_mode_hint()`를 사용한다.
- production `src/`에서는 legacy 생성자 호출과 직접 metadata 변경을 syntax
  test로 차단하고, workspace lib/bin에서는 기존 Clippy `disallowed-methods`를
  방어선으로 유지한다 (`776d604`). 구조 정책은 공개 associated constructor를
  `try_from_origin()`/`from_scanner_recovery()`로 제한하고, private
  `from_metadata()` 호출도 `try_from_origin()`에서만 허용한다 (`0940368`).
  table raw-fallback 승격과 text leading-space 재조정은 sequence/source/mode를
  보존한 채 typed origin으로 envelope를 재구성하도록 이전됐다 (`75a79d5`).
- list, environment, heading, caption, graphic, front-matter, bibliography의
  동일한 full-provenance overlap은 `source_locations_overlap()`으로 공통화됐다
  (`decccd7`). matching identity는 primary/related/expansion의 half-open file
  span만 사용하고 `generated_by`, producer/confidence, truncation은 보지 않는다.
  기존 호환 동작대로 모든 related role과 expansion definition span도 포함한다.
  span 규칙이 다른 inline/text/footnote는 이 mechanical batch에서 제외했다.
- heading, caption, graphic, front-matter의 동일한 unmatched insertion anchor는
  terminal expansion call, related Invocation, primary 순서를 유지하면서
  source-only `call_invocation_primary_anchor()`로 이전됐다 (`694a0ee`). permissive
  legacy deserialize에서 source가 같고 producer만 다른 heading도 같은 위치에
  삽입되며 envelope metadata/payload는 보존된다. bibliography의 expansion→primary
  anchor와 graphic candidate의 producer-dependent path equivalence는 별도 의미
  변경이므로 유지한다.
- lexical false branch뿐 아니라 runtime `\ifnum` false branch의 table
  scanner/fallback event도 executed suppression range로 제거한다. 판정은
  table 시작 anchor에 한정해 cell 내부 phantom/spacing suppression이 visible
  table 전체를 제거하지 않는다.
- runtime-false `minipage`의 scanner-only `BeginLayoutContainer`/
  `EndLayoutContainer`도 environment reconciliation family에 등록해 기존
  suppression range로 제거한다 (`e69cb6d`). visible minipage의 layout pair와
  본문은 유지된다.
- runtime-false `DocumentClass` recovery도 같은 suppression-aware structural
  family에서 제거하며 실제 class와 본문은 유지한다 (`7e24b0a`). Package-derived
  `SetDocumentLayout`도 같은 suppression family에 들어가고, source scan 중의
  class-option in-place mutation은 제거했다. Reconciliation은 suppression을
  통과한 scanner NeurIPS layout만 앞선 surviving class에 `10pt`로 투영하므로
  runtime-false package는 event, class options, Document IR layout을 오염시키지
  않는다 (`f37fd97`, resolved `BUG-025`).
- scanner의 `\twocolumn` / `\onecolumn`도 class options를 즉시 바꾸는 대신
  source-scoped `SetDocumentLayout`을 만든다. Column-command event ID는 semantic
  environment snapshot, recovery refresh, event-ID remap에 함께 보존하고,
  reconciliation을 통과한 event만 앞선 surviving class의 column option으로
  투영한다. 따라서 runtime-false command는 class/IR layout을 바꾸지 않으며
  visible command와 continuation replay는 동일한 column count를 유지한다
  (`a3a39a0`).
- runtime-false `graphicx` package-mode option은 이후 visible graphic의 scanner
  payload에 남을 수 있었다. Direct primitive reconciliation은 scanner에만 붙은
  `draft`/`final`/`demo` 등 package-mode prefix만 execution-owned payload에서
  제거하고, resize/scale 같은 scanner wrapper option은 계속 보존한다
  (`126f383`). Scanner-only graphic에 적용되는 `Gin` default도 source-scoped
  contribution과 execution occurrence를 snapshot에 보존한다. Reconciliation은
  runtime-false contribution만 brace-aware option sequence에서 제거하고 visible
  default, 동일 값의 별도 contribution, local wrapper option을 유지하며 input-exit
  replay와 recovery refresh의 event-ID remap도 보존한다 (`d5714b7`).
- Pro review 뒤 graphic path/extension/package state를 위한 generic scanner mutation
  log는 만들지 않기로 했다. Loaded `overpic`의 실제 `\begin` 실행 경계가 local
  option과 backing path를 소비하고 현재 VM graphic path/extension/default state로
  primitive event를 만든다. 따라서 runtime-false extension과 arbitrary package
  default는 보이는 `overpic`에 도달하지 않고, visible state는 유지되며 package
  shim 없이 같은 이름을 쓴 환경 본문도 소비하지 않는다 (`533d7ee`). 새 scanner
  state family가 event 존재 여부, package loading, pending-option routing 또는
  cross-command deferred semantics를 재현해야 하면 contribution ledger를 늘리지
  않고 bounded `ExecutedSourceSlice`로 wrapper boundary를 이전한다.
- missing input/package/class와 cyclic input에서 만들어지는 scanner
  `RenderDiagnostic`도 같은 suppression-aware family에 등록했다. Runtime-false
  missing input은 diagnostic event를 남기지 않고, visible missing input은 기존
  `Unknown`/low event를 유지하며 input-exit continuation도 같은 결과를 replay한다
  (`2348ff5`).
- non-table `RawFallback`도 suppression-aware environment family에 등록해
  runtime-false unknown environment의 scanner recovery가 남지 않게 했다. Table
  fallback은 cell 내부 phantom/spacing suppression이 visible table 전체를 지우지
  않도록 기존 table-start anchor 전용 경로를 유지한다 (`01b3634`).
- algorithmic `\If`/`\Else`/`\Comment`가 직접 만드는 scanner `Text`/`Space`도
  invocation-aware scanner slot에 등록했다. 따라서 runtime-false 명령의 prefix,
  suffix, note text, explicit space는 제거되고 뒤의 visible 명령은 한 번만 남는다
  (`cba90eb`). 이후 전체 producer 감사에서 찾은 theorem optional title, inline
  formatting/link/unit helper, escaped space/symbol, `\xspace`, overpic overlay,
  nested fallback, color/float text와 recursive-input EOF Space까지 모두 bounded
  ownership으로 이전됐다. EOF Space는 parent input invocation이 소유해 skipped
  occurrence만 제거하고 TeX endline spacing과 changed-child replay를 보존한다
  (`d2e4170`, `ffe6d19`). Manual `Text`/`Space` writer inventory는 닫혔다.
- runtime-false prefix와 visible lossy caption을 같은 macro invocation argument에
  둔 회귀도 추가했다. 이 형태에는 scanner caption이 없으므로 실행이 도달한
  `Fallback`/low caption이 유일한 증거다. Executed caption은 이미 VM control
  flow를 통과했으므로 coarse source suppression을 다시 적용하지 않고 보존하며,
  실제 false branch 안의 macro caption은 계속 생성하지 않는다 (`4520dfd`).
- repeated input의 structured label과 normal/lossy caption은 global scanner event
  anchor로 parent invocation occurrence를 구분한다. Skipped occurrence는 제거하고
  visible occurrence만 execution event와 reconcile하며, 두 visible input은 두
  label을 유지한다. Changed-child input-enter replay는 clean run과 같고, completed
  link/caption이 nested event를 접을 때 dangling anchor도 남기지 않는다
  (`ffe6d19`, `99aa595`). Caption-local snapshot schema는 추가하지 않았다.
- simple inline wrapper(`\emph` 계열)의 직접 scanner text도 invocation-aware slot에
  연결했다. Runtime-false `\emph{Wrong}`은 제거되고 visible `\emph{Right}`은 한
  번만 남으며, 기존 scanner-recovery/medium event가 실행 primitive/high event로
  승격되는 provenance 계약도 golden으로 고정했다 (`829bb34`). 중첩 command를
  포함한 wrapper 분기와 별도 link/unit/symbol helper는 계속 열린 목록이다.
- theorem-like environment의 optional title `Text`와 뒤따르는 `Space`도 하나의
  scanner transaction으로 등록했다. Runtime-false theorem의 title/body/block은
  모두 사라지고 visible theorem의 title/body/block은 한 번씩 유지된다
  (`7c8f2ab`).
- siunitx `\SI`/`\qty`/`\num`/`\si`/range/angle scanner text를 command invocation
  slot에 등록했다. Runtime-false quantity/unit text는 제거되고 visible control은
  한 번 유지된다 (`6ac0dde`).
- `\hyperref`, `\hyperlink`/`\hypertarget`, `\nolinkurl`/`\path`/`\detokenize`의
  direct scanner text도 invocation slot에 등록했다. Runtime-false link label과
  URL text는 제거되고 visible helper는 한 번 유지된다. 실행 가능한 braced
  `\path`는 primitive/high로 승격되는 provenance golden도 갱신했다 (`50bd7d0`).
- escaped text symbol, explicit control-space, `\xspace`가 직접 만드는 scanner
  `Text`/`Space`도 각 invocation slot에 등록했다. Runtime-false helper events는
  제거되고 visible `%`, explicit space, `\xspace`는 각각 한 번 유지된다
  (`17d287e`).
- threeparttable `\tnote` marker text도 invocation slot에 등록했다. Runtime-false
  marker는 제거되고 visible `[marker]` text는 한 번 유지된다 (`623df34`).
- overpic `\put`/`\multiput` overlay text도 overlay invocation slot에 등록했다.
  Runtime-false overpic의 graphic과 overlay text가 함께 제거되고 visible overpic의
  primitive graphic과 overlay text는 유지된다 (`5f6b9a3`).
- phase exit는 열려 있다. 전체 112개 call site 분류와 production/fixture
  migration을 마쳤고, public raw constructor 정의와 실제 Rust call expression은
  모두 0개다 (`0940368`). origin-sensitive semantic-text fixture 3개는
  scanner medium/macro high typed origin으로 이전됐고 (`91a8daa`), synthetic
  semantic-sink fixture 2개는 unknown/low로 이전됐다 (`edbe93c`). golden text와
  compiler diagnostic fixture도 각각 unknown/low와 diagnostic-unknown으로
  이전됐다 (`dc72656`). layout fixture 63개도 ordinary synthetic event 62개는
  unknown/low, `RawFallback` 1개는 fallback origin으로 이전됐다 (`247a647`).
  model serialization fixture 6개도 unknown/low로 이전됐다 (`80ca0e2`). guard
  self-test의 parsed source string 안에 있는 legacy call 예시는 이 inventory에서
  제외한다. 고정 Macro/Medium JSON fixture는 permissive legacy read가 생성자
  제거 뒤에도 유지됨을 검증한다. bibliography unmatched insertion은
  expansion→primary source geometry로 producer와 분리됐다 (`4c24516`). Footnote
  identity도 event sequence correspondence 없이 changed-source refresh 뒤 clean
  build와 같은 allocation phase로 rebase하며, repository audit은 남은 sequence
  사용이 build-local ordering/transaction correlation임을 확인했다 (`ba9424d`,
  `2bc5154`). graphic의 producer-coupled path equivalence는 현재 scanner wrapper
  option과 macro override 방어를 보존해야 하므로 execution identity 뒤로
  보류한다. definition span만 공유하는 반복 macro invocation의 교차 matching
  가능성도 기존 `ARCH-007`의 coarse byte-overlap risk에 속한다.
- M13.2 phase exit는 전체 recovery family의 suppression regression 또는 명시적
  low-confidence expected-failure inventory를 끝낼 때까지 열려 있다. Manual
  `Text`/`Space`, include EOF, repeated label/caption occurrence와 대표 replay는
  닫혔고 diagnostic subtype characterization도 완료됐다. `ARCH-007`의
  skipped-prefix 뒤 visible graphic은 authoritative executed lane의 coarse
  suppression을 제거하고, empty-replacement macro가 소비한 비실행 graphic
  인수는 scanner invocation range로 억제해 닫았다. bibliography는 기존
  execution-anchor reconciliation이 같은 mixed-macro 회귀를 이미 만족한다
  (`9812429`). 남은 blocker는 macro-generated `RawFallback`의 exact isolation이다.
  Pro review는 executed begin에서 source end를 미리 찾아 완성 이벤트를 만드는
  방식을 거부했다. executed end commitment, occurrence identity, dynamic
  environment classification, all-family child ownership, open-capture snapshot
  state가 갖춰질 때까지 `ARCH-007`로 유지한다. 구체
  `ExecutedSourceSlice`, file/revision/expansion identity, public event
  revision/dependency schema, shared diagnostic schema는 더 이상 M13.2 exit
  blocker로 세지 않는다. 각각 M13.4/M13.6 또는 별도 readers-first architecture
  stream의 책임이다.
- internal compiler의 path-based build dependency는 final reconciled
  `GraphicRef`/`IncludePdf`를 추적한다. 보이는 missing asset은 추적하고
  runtime-false asset은 제외한다 (`9ed7a09`). 이 read set은 cache invalidation
  선행 단위일 뿐 semantic `DependencyId`나 event identity 증거가 아니다.

2026-08-11 Pro review 결정:
- 새 write 경로는 opaque `EventOrigin`으로 제한하되 기존 wire field/tag와
  permissive legacy deserialization은 유지한다. typed write validation과
  legacy read strictness는 별도 migration이다.
- serialized `Command`를 지금 `CompatCommand`로 rename하지 않는다. `Shim`,
  `BblParser`를 포함한 실제 생산자 분류 뒤 별도 schema migration으로 다룬다.
- lossy executed event의 현재 `Fallback`/low projection과 diagnostic의
  `Unknown`/low projection을 유지한다. taxonomy 정규화는 consumer와
  reconciliation audit 뒤 별도 semantic change로 진행한다.
- 모든 `new()` call site를 분류하기 전 raw compatibility API를 제한하거나
  제거하지 않는다는 선행 조건은 fixture 이전으로 충족됐다. 후속 Pro review에
  따라 두 raw 생성자는 함께 제거했고 (`0940368`), wire field/tag와 permissive
  serde read는 바꾸지 않았다. typed constructor 경계가 sanctioned write path를
  제한할 뿐 public field/serde로 만들 수 있는 모든 표현값의 유효성을 보장하지는
  않는다.
- 후속 Pro review는 네 개의 동일 insertion anchor만 source-only로 바꾸고,
  bibliography anchor, graphic equivalence, sequence/source reuse는 각각 별도
  RED로 남기도록 결정했다. file/revision/expansion identity가 없는 임시 타입을
  `ExecutedSourceSlice`로 명명하거나 snapshot/wire에 넣지 않는다. 후속 독립
  RED는 bibliography의 valid Macro/lossy origin이 동일 provenance에서 같은
  삽입 순서를 갖도록 고정했고, bibliography 전용 expansion→primary anchor로
  닫혔다 (`4c24516`). graphic equivalence는 현재 scanner provenance에서
  안전한 변경 근거가 없어 execution identity 뒤로 보류한다.

2026-08-12 Pro review 결정:
- schema v5와 현재 Rust variant/wire tag를 유지하고, 먼저 sanctioned
  first-party production-write taxonomy만 닫는다. opaque `EventOrigin` writer
  image는 `Primitive`, `Macro`, `ScannerRecovery`, `Fallback`, `Unknown` 다섯
  variant이며 production AST guard가 `Command`, `Shim`, `BblParser` 직접
  construction과 blanket `From<GeneratedBy> for EventProducer`를 막는다
  (`ba887bf`).
- schema-v5 full-stream fixture는 `command`, `shim`, `bbl_parser`를 exact
  round-trip하고, active semantic snapshot은 세 compatibility-only producer를
  모두 거부한다. 따라서 writer closure와 legacy read/round-trip compatibility를
  별도 완료 조건으로 유지한다.
- `Command` rename, schema v6, 새 `Shim`/`BblParser` semantics는 실제
  producer/consumer invariant와 readers-first, rollback-safe migration 계획이
  함께 생길 때까지 보류한다.
- 후속 milestone review는 M13.2와 M13.4의 순환 gate를 해소했다.
  M13.2는 schema-v5 event/reconciliation baseline만 닫고, source registry,
  exact revision, lexical token origin, expansion/scoped command identity,
  readers-first snapshot capability, validated `ExecutedSourceSlice`는 이 순서로
  M13.4에서 도입한다. M13.6은 family별 consumer migration과 최종 scanner
  retirement만 소유한다.
- old path-only snapshot은 identity를 추론해 승격하지 않는다.
  `LegacyPathOnly`는 기존 동작만 유지하고 slice construction을 거부하며,
  `IdentityComplete(context)`만 같은 registry/interner/expansion context에서
  validated slice를 만들 수 있다. Fresh rebuild/rebase는 새 context를 만든다.
- M13.3은 M13.4와 sibling branch다. `ba9424d` 뒤 별도 independence proof가
  source/revision/expansion/path/span/build-rev 의존 없음, local
  `ControlSequenceId` lifetime 유지, wire/checkpoint format 불변, snapshot 및
  replay differential equivalence를 증명할 때만 bounded ownership migration을
  시작한다.
- public event identity/revision/dependency와 shared diagnostics는 별도
  readers-first architecture stream이다. singular `EventMeta` field를 미리
  가정하거나 build `rev`/`DepTrace`를 source revision/semantic dependency로
  재해석하지 않는다.

- 장기 versioned taxonomy target에는 `Primitive`, `Macro`, command/shim/BibTeX
  계열 producer, `ScannerRecovery`, `Fallback`, `Unknown`을 명시하되, 현재
  schema-v5 compatibility tag를 구현된 writer semantics로 오해하지 않는다.
- sanctioned constructor가 raw producer/confidence 쌍 대신 검증된
  `EventOrigin`을 필수로 받게 한다.
- 현재 `event_id`를 build-local `sequence`로 정직하게 versioning한다.
- whole-source scanner는 미이전 event family의 명시적 low-confidence
  compatibility bridge와 debug differential로만 동결하고 새 기능을
  추가하지 않는다.
- M13.4에서 identity-complete execution context와 validated internal
  `ExecutedSourceSlice`를 먼저 고정한다. M13.6에서 family별 whole-source
  bridge를 제거하고 이 interface 또는 별도 리뷰된 failure/dispatch-bounded
  input을 production recovery 경로로 만든다.
- mouth/expansion/execution/lowering/checkpoint/layout/rendering이 공유하는
  diagnostic schema는 dependency-neutral canonical owner와 transport adapter
  versioning을 별도 리뷰한 뒤 진행한다.

완료 조건:
- false conditional leakage는 family별 suppression test로 제거하거나 이전
  전까지 known failing characterization으로 드러내며 high-confidence
  output으로 숨기지 않는다.
- scanner recovery event는 medium/low confidence로 식별된다.
- 모든 non-fallback event 생성 경로가 producer/confidence를 명시한다.
- sequence를 revision-stable identity로 사용하지 않는다.
- `StableEventId`는 M13.4의 token/expansion origin 이전에는 만들지 않는다.

### M13.3 Eqtb And SaveStack

상태: `in progress`

현재 구현:
- `Count`, `Dimen`, `Skip`, `MuSkip`, `Toks`, `CatCode`는 `EqKey` 기반 Eqtb와
  SaveStack assignment/restore 경로를 사용한다.
- control-sequence definition, `\let`, lookup, group unwind는
  `EqKey::ControlSequence(String)`/`EqValue::ControlSequence(Box<Meaning>)`과
  SaveStack을 공통 owner로 사용한다 (`c640efb`, `775cc22`). Borrowed-name hot
  path를 위해 Eqtb 내부 map은 분리하되 assignment/restore 의미는 하나이며,
  interner-local `ControlSequenceId` lifetime은 바꾸지 않았다.
- 기존 `ControlSequenceScopes` production owner는 제거됐다. Mathcode/delcode도
  typed Eqtb/SaveStack owner, source primitive, strict snapshot capability와
  checkpoint suppression까지 이전됐다. 다만 font/box/remaining parameter,
  persistent root/state hash가 남아 있어 phase exit는 계속 열려 있다.
- production owner 이전용 독립성 gate는 green이다. CI diff guard가 V3 owner
  file 변경을 감지하면 허용 경로 밖 production diff와 신규
  identity/provenance/persistence symbol을 거부한다 (`2289907`). VM continuation
  safety 2, semantic capture 22와 기존 `scopes` JSON shape는 decode-equivalent
  golden/restore fixture로 고정됐다 (`fe6b4df`). Nested local/global shadow,
  `\globaldefs`, group unwind, input-exit JSON checkpoint replay는 output, scope,
  events, diagnostics, transcript, registers와 visible/suppressed recovery가 clean
  run과 같음을 검증한다 (`d9cdf02`).
- 이 differential은 event capture expansion marker가
  `\globaldefs → \count251` 같은 register alias와 뒤따르는 assignment syntax
  사이를 끊는 버그도 드러냈다. Count/dimen/skip/toks register alias expansion은
  markerless로 실행해 assignment 의미를 보존한다 (`d9cdf02`). 같은 이름의
  global control-sequence assignment가 모든 pending local restore를 취소하도록
  TeX 호환 전제 동작도 먼저 고정했다 (`f66cdbf`).
- `775cc22`는 snapshot schema/version을 바꾸지 않고 Eqtb+SaveStack에서 기존
  `VmSnapshot.scopes`를 투영한다. Macro/primitive/token, fresh interner,
  open-group restore, input-exit replay, module base precedence, `aftergroup`,
  direct-global helper 계약이 green이다. `f9f23ef`는 restore chain을 모의
  unwind해 root/current/previous level 불변식을 fail-closed로 검증한다.
- Pro 리뷰 후 `5ca539e`, `b4c2695`는 두 이름과 begin/end/local/global 동작을
  depth 3, 길이 7까지 전수 생성해 매 단계의 exact layer와 visible lookup을
  독립 layered oracle과 비교한다. 같은 meaning을 여러 중첩 layer에 다시
  쓰는 경로도 실제 생성됐음을 assertion으로 고정했다. 현재 `Meaning`과
  `SnapshotMeaning`에는 `Undefined` variant가 없으므로 absence는 restore의
  `Option<EqEntry>::None`으로만 표현되고, 지원하지 않는 `undefined` wire
  meaning은 decode에서 거부된다.
- `824b51c`는 control-sequence meaning만 box해 register-only `EqValue`와 같은
  24-byte enum 크기를 유지한다. 전용 `BTreeMap<String, EqEntry>`의 borrowed
  lookup은 hot path에서 `String`을 새로 만들지 않는다.
- `b4d1500`은 author front-matter의 `and`/`thanks`를 Eqtb에서 임시 교체하지
  않고 full-expansion 호출에 lexical protection 목록을 전달한다. 이 목록은
  중첩 `\expanded`와 `\expandafter`에도 전파되며 canonical meaning과
  SaveStack history를 변경하지 않는다.
- legacy open-group snapshot에는 register restore history가 없다는 기존
  한계를 유지한다. Restore가 `scopes`로 재구성한 group frame은
  control-sequence restore만 기록하므로, restore 뒤 그 열린 group에서 새로
  할당한 register/catcode가 group 종료 시 snapshot 값으로 되돌아가는 새
  동작을 만들지 않는다 (`340ea72`). Group-end에서 이 Eqtb restore 다음에
  실행되는 source catcode-overlay cleanup은 frame map의 `retain`만 수행하고
  lookup/event/diagnostic/callback이 없어 합쳐진 control-sequence restore의
  순서 변경은 관찰 불가능하다고 audit했다.
- `99a55ae`는 root가 없는 `scopes=[]`를 restore mutation 전에 명시적으로
  거부한다. `90a7628`은 이를 `Vm::try_restore`의 typed error로 바꾸고 모든
  primitive reference도 VM/interner mutation 전에 검증한다. Persisted
  checkpoint를 받는 `tex-bootstrap`의 production restore 네 곳은 이 fallible
  API를 사용하며, `Vm::restore`는 trusted compatibility wrapper로만 남는다.
  Root-only/nested empty layer와 runtime 한계 1000, 기존 restore가 허용하던
  1001-depth empty layer는 exact round-trip해 새 depth policy를 만들지 않는다.
- `d58f4e0`은 restored legacy CS-only frame이 register predecessor를 기록할 수
  없는 경우를 `SaveDisposition::UntrackedLegacyFrame`으로 드러내고, 그 write를
  effective level 0으로 canonicalize한다. Legacy unwind 뒤 값/level이 유지되고
  이후 normal group이 같은 root predecessor를 정확히 복원한다.
- `scripts/check_v3_cross_version.py`는 owner 이전 직전 `f66cdbf`와 지정
  candidate를 별도 detached worktree에서 실제 빌드한다. `e5a630e`가 추가한
  두 번째 fixture는 `{x=R,y=G} / {x=L} / {} / {x=L,z=Z}` 네 layer에
  equal-value repeat, empty layer, absent predecessor, global cancellation을 한
  snapshot에 결합한다. 두 방향의 pre-continuation selected scope object 전체가
  같고 key/kind golden, output `LGZLGALGARGA`, 진단 0을 만족해야 한다.
- 정확한 `cd64df6` detached clean worktree에서 tex-vm lib 660, 관련 integration
  102, tex-bootstrap lib 64, Python guard/matrix 11, 양방향 두-fixture matrix,
  canonical workspace Clippy와 fmt가 모두 green이다. `cd64df6`은 author 전용
  `\expandafter` regression도 고정한다. 최종 Pro 재검토
  (`6a7c6421-1a38-83ee-af57-7dee503ceced`)는 이 bounded control-sequence
  ownership slice를 `PROCEED`(confidence 0.92)로 판정했다. 이 판정은 이후의
  unrelated semantic-suppression commit이나 M13.3 전체 완료로 확장하지 않는다.
- closeout hardening 중 production crate의 asserting `Vm::restore` 재사용을
  막는 Clippy/CI source guard는 `00c8ee3`에 landed했다. Persisted restore는
  `Vm::try_restore` 경계를 유지한다.

첫 미이전 assignment class인 muskip은 기존 snapshot에 상태와 allocation
cursor가 전혀 없어, 단순 owner 이전이 아니라 별도 readers-first migration으로
진행한다. Pro schema review `6a7c6961-a170-83ee-be0f-746c526eb3ac`는
hybrid reader-first/runtime-only 첫 단계를 `PROCEED`(confidence 0.87)로
판정했으며 durable muskip writer 활성화는 승인하지 않았다.

- `e3bec73`의 exact `00c8ee3` binary fixture는 field-only muskip을 old raw
  reader가 성공으로 읽고 상태를 버림을 증명한다. 같은 old binary는 nested
  versioned raw document를 거부하고, versioned-only checkpoint는 읽되 replay
  하지 않으며, dual-lane checkpoint는 legacy lane으로만 안전 재생한다.
- `dcbee7c`는 missing/unreadable prior checkpoint를 typed cache miss로
  정규화하고 compiler가 low-level loader를 직접 호출하지 못하게 policy test를
  추가했다. 호환되지 않는 cache는 사용자 실패가 아니라 이전 revision 탐색이나
  source rebuild로 귀결된다.
- `1d29aaa`는 writer가 없는 semantic document reader를 추가했다. 문서 format은
  `latexd.vm-snapshot`, 독립 semantic schema는 1이며 typed capability 문자열을
  header에서 state보다 먼저 검증한다. 알려진 schema의 unknown document/state
  field를 거부하고, legacy flat snapshot normalizer와 decode→fallible restore의
  mutation-free error boundary를 제공한다. 이 단계의 supported capability 집합은
  비어 있어 `eqtb.muskip.scalar-v1` 문서를 명시적으로 거부했다.
- `8d91fd3`은 checkpoint envelope schema 2를 유지하면서 reader-only
  `versioned_snapshot.document` lane을 추가했다. Internal attachment는
  none/legacy/versioned 중 정확히 하나이고, compiler와 replay selection은 lane
  provenance를 보존하는 `snapshot_for_restore()`만 사용한다. Dual lane은 semantic
  decode 전에 거부되고 unsupported/malformed/restore-invalid versioned state는
  production reuse에서 unreadable cache miss 또는 replay-unsafe로 닫힌다.
- 두 번째 Pro review `6a7c7c89-9d74-83ee-afd4-da353328b99f`는
  **REVISE**(high confidence)를 반환했다. 그 지적에 따라 정의되지 않은
  `state_hash`를 제거하고, parent serializer/save의 zero-byte·zero-filesystem
  preflight, metadata×attachment truth table, legacy write eligibility hook, 전체
  public-field caller migration, 실제 production envelope 양방향 검증을
  `8d91fd3`에 포함했다. Versioned serializer는 여전히 명시적으로 disabled이며
  active production writer는 legacy flat `VmSnapshot`만 쓴다.
- exact `8d91fd3` detached worktree에서 tex-checkpoint 72, tex-vm 668, Python
  policy/matrix 10, latexd focused 2, workspace test-target check, canonical Clippy,
  fmt가 green이다. `00c8ee3` old/new production envelope는 양방향 output `R`을
  재생하고, versioned-only는 hit, dual/unsupported/malformed envelope는 모두
  unreadable miss다.
- closure Pro review `6a7c8fce-8c90-83ee-8648-f7bbbdd8c596`는 reader-only
  phase를 `PROCEED`(confidence 약 0.87)로 닫되 다음 순서를 `REVISE`했다.
  Versioned/document writer만 disabled이고 durable legacy writer는 active이므로,
  runtime-only가 곧 replay-neutral이라는 전제를 두지 않는다. 현재
  `required_capabilities()`의 empty 구현은 자동 fail-closed 보장이 아니라 다음
  state-derived gate를 넣을 enforcement seam이다.
- `a2466c7`은 `LegacyOnly` 정책을 hard serializer backstop과
  preamble/shipout/input-boundary capture 결정에 함께 적용한다. Required
  capability가 있는 snapshot은 production save 오류로 넘기기 전에 attachment가
  suppression된다. 현재 snapshot은 모두 legacy-compatible이므로 synthetic
  capability policy RED/GREEN과 세 category source guard를 먼저 고정했으며, 실제
  muskip-bearing snapshot의 zero-byte/zero-filesystem/laundering 회귀는 첫
  capability-bearing state와 원자적으로 추가한다.
- `b809c30`은 runtime-only owner를 추가했다. `EqKey::MuSkip`과
  `EqValue::MuGlue(MuGlueScalarV1)`는 기존 `Skip/Glue`와 타입이 분리되고 모든
  local/global unwind는 공통 `Eqtb::assign`/SaveStack을 사용한다. 독립 muskip
  cursor는 skip cursor와 별도로 256에서 시작하며, muskip field가 없는 legacy
  snapshot restore는 changed skip cursor와 무관하게 이 초기값을 복원한다.
- `f899127`은 runtime owner의 complete in-memory snapshot barrier를 닫았다.
  `VmSnapshot`은 exact legacy DTO인 `LegacyVmSnapshotV1`과 독립
  `muskip_registers`/`next_muskip_register`를 함께 소유하고, legacy decode는 빈
  muskip map과 cursor 256을 복원한다. Map이 비어 있지 않거나 cursor가 256이
  아니면 state-derived `eqtb.muskip.scalar-v1` capability가 생기며, raw legacy
  serializer와 checkpoint parent preflight가 capability-bearing state의 byte 생성을
  모두 거부한다. Preamble, shipout, input-boundary capture는 attachment를
  suppression하고 source rebuild로 귀결하며, laundering normalization과 cursor-only
  state도 같은 gate를 통과한다.
- `5a7bd82`부터 legacy-compatible state hash도 정렬된 exact legacy projection을
  사용한다. Non-legacy state의 complete fingerprint는 같은 canonical legacy
  projection, ordered capability, canonical muskip map, cursor를
  length-delimited/domain-separated 입력으로 포함해 suppression된 재캡처도 상태
  변화를 구분한다. 이 fingerprint는 writer policy/lane과 무관한 semantic metadata
  identity이며 versioned wire 표현이나 wire-byte hash로 간주하지 않는다.
- Exact `f899127` detached worktree에서 tex-vm 전체, tex-checkpoint 전체,
  workspace test-target check, canonical Clippy/fmt, Python guard, 실제
  `00c8ee3` old/new binary migration matrix가 green이다. Candidate legacy
  bundle/envelope와 baseline envelope는 output `R`을 안전 재생하고,
  versioned-only는 hit, dual/unsupported/malformed는 unreadable miss다.
- Complete-snapshot Pro review
  `6a7ca2a2-afa4-83e8-aad8-f7381d3e7695`는 이 범위를
  `PROCEED`(confidence 0.82)로 판정했다. 후속 `f02a4cd`는 legacy DTO의 unknown
  field를 fail-closed로 거부해 예약 muskip field가 legacy lane에서 유실되는 것을
  막고, cursor 256 미만을 interner mutation 전에 거부한다. Cursor-only suppression과
  기존 legacy attachment를 suppression 재캡처가 실제 파일에서 제거하는 회귀도
  production loader/save 경계에 고정했다.
- Public `LegacyVmSnapshotV1`로의 명시적 projection은 의도적으로 lossy할 수 있다.
  Production persistence는 `VmSnapshot` 정책 경계만 사용하므로 현재 repository
  safety blocker는 아니지만, public API 안정화나 versioned capability 지원 전에는
  projection을 제한하거나 손실 계약을 명시해야 한다. 현재 이름이 넓은
  `normalize_legacy_vm_snapshot`도 그때 versioned normalization과 분리한다.
- `6604eb7`의 source-level muskip slice는 `\newmuskip`, `\muskipdef`, raw `\muskip`,
  markerless register alias, `\the`, local/global/`\globaldefs`, 그리고
  `\advance`/`\multiply`/`\divide`를 typed owner에 연결한다. Scalar-v1 범위는 base
  `mu`만 보존하며 명시적 nonzero `plus`/`minus` component는 전체 RHS를 소비하되
  기존 값을 바꾸지 않는다. 음수 index, 0 divisor, `MIN / -1`, allocator 고갈은
  wrap/panic/후속 prefix 또는 `\afterassignment` 누수 없이 종료한다.
- Alias-only/deferred state는 `eqtb.muskip.alias-v1`을 요구한다. Visible scope뿐 아니라
  모든 serialized scope history, token register, aftergroup/afterassignment/end-document
  hook, continuation token, source-end hook, module option body를 검사한다. 동적 이름은
  exact semantic 판정을 약속하지 않고 conservative may-depend 정책을 사용한다.
  따라서 persisted `\csname`, `\ifcsname`, `\@nameuse` 또는 그 primitive alias도
  capability를 요구하며 false-positive attachment suppression은 허용한다. 이는 unsafe
  legacy replay보다 fresh source rebuild를 선택하는 명시적 호환성 계약이다.
- Alias/scalar capability state는 legacy serializer에서 첫 byte 전에 거부되고,
  explicit legacy projection decode도 같은 구조 판정으로 fail-closed된다. Preamble,
  shipout, input-boundary attachment는 모두 none이며, compiler unchanged-tail reuse는
  필요한 모든 prior page checkpoint가 실제 restore 가능할 때만 선택된다. Suppressed
  state가 있는 다음 revision은 사용자 오류 대신 source rebuild로 동일 output을 만든다.
- Source implementation Pro review `6a7cb02d-855c-83ee-9ffe-36371addf309`은 초기
  candidate를 **REVISE**(confidence 약 0.90)로 판정했다. 지적된 dynamic-name
  laundering, lossy plus/minus, division overflow, failure-completion 누수는 각각
  RED/GREEN으로 닫았다. Mid-command capture 지적은 input-enter가 primitive token을
  requeue한 snapshot이고 input-exit가 dispatcher boundary라는 실제 구조로 기각했다.
  Primitive legacy meaning은 enum ordinal이 아니라 string name DTO이므로 variant 삽입에
  따른 wire discriminant 위험도 해당하지 않는다. 이 source-only 단계에서는
  versioned supported capability 집합과 durable writer를 계속 비활성으로 유지했다.
- `2cad7c2`는 `eqtb.muskip.alias-v1`과 `eqtb.muskip.scalar-v1` reader를 활성화한다.
  Document header의 format/schema/지원 capability를 state보다 먼저 검사하고, raw
  state를 strict duplicate-aware visitor로 읽은 뒤 exact `LegacyVmSnapshotV1`과 두
  muskip field를 결합한다. 선언 capability와 state-derived capability 집합은 정확히
  같아야 하므로 누락과 false claim을 모두 거부한다. Alias-only, scalar-only, 두
  capability 조합은 각 의미 상태에 맞게 복원되며 durable versioned writer와
  capability-bearing legacy writer는 계속 비활성이다.
- Capability-reader Pro review `6a7da491-0088-83ea-857d-c30bb49ea813`는 초기
  candidate를 **REVISE**(confidence 약 0.88)로 판정했다. `serde_json::Value`가
  duplicate state member를 leaf decoder 전에 소실시키는 blocker를 직접 document,
  nested checkpoint, production gzip+base64 envelope RED로 재현했다. Raw JSON은
  `StoredCheckpointWire` → `VersionedSnapshotSlotWire` → document state 전 경로에서
  보존하고, duplicate state/register member와 noncanonical register index를
  fail-closed로 거부하도록 수정했다. 기존 production save의 sentinel/temporary-file
  불변성과 cursor 255/`u32::MAX` allocator 비랩 회귀도 재확인했다.
- 확장된 exact `00c8ee3` matrix에서 현재 reader는 scalar envelope를 replay-safe
  hit로 복원해 `[2.5mu][3mu][3mu]`를 만들고, duplicate cursor envelope는 unreadable
  miss다. 같은 scalar envelope를 pre-reader binary가 읽으면 versioned field를
  보존하되 snapshot attachment가 없어 replay-safe가 아니며 source rebuild 경계로
  넘어간다. Legacy 양방향 호환, dual lane, future capability, malformed 문서 결과도
  유지된다. Reader 전체 gate는 tex-vm 663 unit+모든 integration, tex-checkpoint
  49+12+21, latexd lib 237, workspace test-target check, canonical Clippy/fmt가 green이다.
- `436e246`은 canonical versioned muskip document와 checkpoint attachment writer를
  구현하되 production 정책을 기존 public `SnapshotWritePolicy::LegacyOnly`에 고정한다.
  `VmSnapshotDocument::from_snapshot`과 custom serializer는 complete state에서
  capability header를 유도하고 format/schema/지원 capability/exact state equality를
  첫 byte 전에 검증한다. Scalar-only, alias-only, combined shape는 strict reader로
  round-trip하며 migration probe도 같은 실제 serializer output을 사용한다.
- Versioned lane 선택, bundle serializer, builder, save helper는 crate-private
  `SnapshotWriteMode`로만 접근할 수 있다. Public policy enum에는 versioned variant가
  없음을 compile-fail doctest로 고정했고, public builder/Serde/save는 모두 상수
  `LegacyOnly`를 주입한다. Capability-free state는 private full policy에서도 legacy
  lane에만 배치된다. 이미 versioned lane에 들어온 같은 state는 direct checkpoint,
  late-invalid-child bundle, private policy serializer, public atomic save에서 출력이나
  파일 변경 전에 거부된다. Invalid public slot도 nested document를 선검증한다.
- Disabled-writer Pro review
  `6a7db198-0c34-83e8-8630-f204d8985b8f`는 초기 evidence packet을 **REVISE**했다.
  가장 중요한 exact-lane 우려는 구현이 이미 `Some(Versioned)` equality를 사용했고
  기존 integration fixture도 empty-capability versioned lane을 거부했지만, direct,
  late-child, private full-policy, filesystem matrix를 추가해 명시적으로 닫았다. 공개
  enum의 새 variant는 실제 API/semver 위험이라 제거하고 private routing으로 옮겼다.
  Slot zero-byte preflight는 기존 custom serializer를 새 regression으로 확인했다.
  Reader/write semantic-validity closure, golden byte/insertion-order contract, 세 checkpoint
  category의 enabled-path restore, resource/telemetry는 activation 전 `ARCH-014` gate로
  남긴다.
- `436e246` 검증은 tex-vm 663 unit+모든 integration(document contract 23),
  tex-checkpoint 54+12+21+doctest, latexd lib 237, workspace test-target check, canonical
  Clippy/fmt, Python 8을 통과했다. Exact `00c8ee3` matrix에서 canonical raw muskip
  document는 pre-reader가 거부하고, candidate envelope는 `[2.5mu][3mu][3mu]`로
  replay-safe hit이며, pre-reader envelope는 attachment 없이 source rebuild 경계에
  남는다. Production이 유기적으로 생성하는 versioned checkpoint는 여전히 0이다.
- `059be28`은 이 0-artifact invariant를 production build artifact에서 관찰할 수
  있게 한다. Internal/external `build-meta.json`은 shared
  `SNAPSHOT_WRITE_POLICY`를 `checkpoint_writer_policy: "legacy_only"`로 기록하고,
  실제 완성 bundle의 none/legacy/versioned attachment 수를
  `checkpoint_attachment_counts`에 기록한다. Muskip state suppression은
  `none=N, legacy=0, versioned=0`, 정상 legacy state는 `legacy>0, versioned=0`으로
  고정된다. 두 field가 없는 이전 build metadata는 `legacy_only`와 zero counts로
  읽히므로 additive artifact compatibility를 유지한다. 이는 관측 gate이며 writer
  activation이나 외부 policy injection API가 아니다.
- Resource audit에서 envelope reader는 선언한 uncompressed length까지만 gzip stream을
  읽고 정확히 1 byte를 더 확인해 초과를 거부하며, 8 GiB ceiling도 해제 전에
  검사함을 재확인했다. Workspace의 남은 `arxiv-basic` checkpoint 표본은 최대 약
  1.17 MiB지만 모두 현재 compact envelope의 representative uncompressed corpus가
  아니므로 이를 근거로 production cap을 임의 축소하지 않는다. Writer가 자신이 만든
  artifact를 reader가 거부하지 않도록 현재 8 GiB ceiling은 측정과 무관하게 save에도
  먼저 대칭 적용한다. 더 낮은 production cap만 실제 long-paper uncompressed size/RSS
  측정 뒤 read/save에 함께 적용한다.
- `d1fc0c2`는 Pro review의 writer/read semantic-validity gap을 닫았다.
  `Vm::try_restore`의 context-independent root-scope, muskip cursor, primitive-name
  validation을 writer와 공유한다. 따라서 exact capability header를 가진 문서라도
  root scope가 없거나 cursor가 256 미만이거나 unknown primitive를 참조하면 canonical
  document serializer가 첫 byte 전에 실패하고, 이를 감싼 slot/checkpoint preflight도
  같은 판정을 사용한다. Reader의 기존 decode→fallible restore 두 단계와 error type은
  유지된다. Tex-vm 전체(document contract 24), tex-checkpoint 전체, latexd lib 237,
  workspace check/Clippy/fmt와 exact `00c8ee3` matrix가 green이다.
- `1a91712`는 같은 snapshot instance를 재사용한 기존 determinism test가 놓친
  `HashMap` seed/order 의존을 독립 VM RED로 재현했다. Canonical writer는 outer
  serializer를 열기 전에 exact legacy projection을 정렬된 `serde_json::Value`
  object로 정규화하고 두 muskip field를 충돌 검사 후 삽입한다. 따라서 의미상 같은
  독립 snapshot은 byte-identical하며, future legacy DTO가 reserved muskip key를
  추가하면 duplicate output 대신 zero-byte error가 난다. Scalar-only, alias-only,
  combined compact JSON의 exact length+Blake3 golden을 고정했고 서로 다른 test
  process에서도 document contract 25가 같은 digest로 통과한다. 여기서 canonical은
  현재 지원 `serde_json` compact encoding의 고정 bytes를 뜻하며 임의 serializer나
  RFC canonical JSON 일반 계약을 뜻하지 않는다. Full tex-vm/checkpoint/latexd,
  workspace check/Clippy/fmt와 `00c8ee3` matrix도 green이다.
- `c92f53a`는 production builder가 checkpoint wire와 별개인 typed
  `CheckpointBundleBuild`를 반환하게 하고, 실제 capture candidate가 탈락한 이유를
  `unsafe_continuation`과 `unsupported_capabilities`로 집계한다. Preamble과 input
  boundary는 항상 후보이고, shipout snapshot이 애초에 없는 page는 suppression으로
  오계수하지 않는다. Internal compiler는 성공한 build의 이 counts를 additive
  `checkpoint_suppression_counts`로 `build-meta.json`에 기록한다. Muskip source
  rebuild 회귀는 모든 후보를 unsupported capability로, unsafe preamble 회귀는
  정확히 1건을 unsafe로, 정상 legacy build와 external build는 zero counts로 고정한다.
  이전 metadata는 missing field를 zero로 읽는다. 이 수치로 conservative dynamic-name
  suppression 비용을 측정할 수 있지만 write-time lane mismatch/invalid-document error
  telemetry까지 대체하지는 않는다. Tex-checkpoint 55+12+21+doctest, latexd lib 237,
  workspace check/Clippy/fmt와 exact `00c8ee3` matrix가 green이다.
- Follow-up Pro review `6a7dc38f-c90c-83e8-bcaf-991e258ab10f`는 현재 disabled
  versioned-muskip writer phase 종료를 **APPROVE**(confidence 0.84)했다. Public/default
  checkpoint builder/Serde/save 중 versioned lane을 허용하는 경로와 현재 phase를
  무효화하는 P0/P1 결함은 발견하지 못했다. 단, public
  `VmSnapshotDocument::from_snapshot`과 document `Serialize`로 raw versioned document
  bytes를 만드는 것은 의도된 document API이며, “비활성”은 checkpoint attachment
  emission lane에 한정한다. 결론은 **disabled writer core complete / production writer
  activation blocked**이다.
- 같은 review가 activation 전 repository-local P1을 category-complete enabled path,
  policy-independent semantic state hash contract, future policy 값을 보존하는 tolerant
  metadata observation, reader의 현재 8 GiB ceiling과 같은 save admission, typed
  write-failure telemetry, exact release feature/profile reproducibility로 분류했다. Reader
  fleet/rollback floor와 source-rebuild 신뢰성, representative size/RSS, production
  filesystem semantics는 저장소 green만으로 닫을 수 없는 외부 evidence다.
- `0723906`은 첫 P1인 category coverage를 닫았다. Legacy preamble과 muskip-bearing
  shipout/input-boundary를 한 private full-policy bundle에 넣고, 두 category가 정확히
  versioned lane을 택하며 metadata를 보존한 채 compact envelope save/read,
  `Vm::try_restore`, `[2.5mu][category]` replay까지 통과함을 고정한다. Partial capability와
  unsafe continuation은 두 category에서 각각 `unsupported_capabilities=2`와
  `unsafe_continuation=2`로 suppress되고 attachment는 none이다. Bundle-owned
  `CheckpointAttachmentCounts`가 test와 compiler `build-meta.json`의 실제 lane 집계를
  함께 소유한다. `VmRestoreError`의 현재 세 variant도 모두 shared preflight가 판정하며
  `try_restore`에는 그 뒤 fallible tail이 없음을 재감사했다. Tex-checkpoint
  58+12+21+doctest, latexd lib 237, workspace check, canonical Clippy/fmt가 green이다.
- `5a7bd82`는 두 번째 P1인 semantic state-hash contract를 실제 RED로 닫았다.
  기존 legacy branch와 non-legacy fingerprint의 legacy projection은 nested
  `HashMap` iteration order를 그대로 hash해 독립 생성한 동등 snapshot이 서로 다른
  값을 냈다. 이제 두 branch 모두 정렬된 `serde_json::Value` projection을 입력으로
  사용하고 함수 이름과 주석도 policy-independent semantic identity를 명시한다.
  Legacy/muskip golden, 독립 VM equality, scalar/alias/cursor/legacy-field mutation,
  production suppression/private versioned routing equality가 이를 고정한다. 소비자는
  `CheckpointMeta.vm_state_hash`와 같은 bundle의 `checkpoint_id` 생성뿐이고 reader가
  재계산 비교하지 않으므로 새 capture ID는 canonical 값으로 한 번 전환되지만 기존
  bundle read/replay contract는 유지된다. Tex-checkpoint 59+12+21+doctest, latexd lib
  237, workspace check, canonical Clippy/fmt와 exact `00c8ee3` matrix가 green이다.
- `3c6798b`는 세 번째 P1인 writer-policy metadata forward tolerance를 닫았다.
  `BuildMeta.checkpoint_writer_policy`가 strict route-control enum을 직접 읽어 미래
  `"future_versioned_muskip"` 값에서 전체 metadata decode를 실패시키는 RED를 추가했다.
  새 `SnapshotWritePolicyObservation`은 `legacy_only`를 typed value로, 그 밖의 문자열을
  `Other(String)`으로 손실 없이 보존·재직렬화한다. Builder/save는 이 observation을
  받지 않고 기존 단일 public `SnapshotWritePolicy::LegacyOnly`와 crate-private mode만
  사용하므로 tolerant reader가 activation surface를 다시 만들지 않는다. Missing field
  default와 internal/external metadata의 기존 `"legacy_only"` wire도 유지된다.
  Tex-checkpoint 59+12+21+doctest, latexd lib 237, workspace check, canonical Clippy/fmt가
  green이다.
- `499db9a`는 네 번째 P1인 reader/writer resource admission 대칭을 닫았다.
  Public save와 envelope load가 같은 8 GiB uncompressed ceiling을 주입하고, streaming
  `IntegrityWriter`가 limit을 넘기는 write를 typed
  `CheckpointUncompressedSizeLimitExceeded { attempted, limit }`로 중단한다. Test-only
  작은 limit에서 exact byte save/read는 성공하고 +1 byte save는 persist 전에 실패하며
  기존 sentinel target과 directory entry 수가 유지되어 temporary file cleanup도
  확인된다. 이 correctness ceiling은 이제 닫혔고, representative long-paper size/RSS를
  근거로 더 낮은 운영 상한을 정하는 일만 rollout evidence로 남는다. Tex-checkpoint
  60+12+21+doctest, latexd lib 237, workspace check, canonical Clippy/fmt와 exact
  `00c8ee3` matrix가 green이다.
- `2469a35`는 다섯 번째 P1인 typed write outcome telemetry를 닫았다.
  Checkpoint save는 low-cardinality `lane_mismatch`, `invalid_document`,
  `bundle_preflight`, `size_limit`, `serialization`, `integrity_envelope`, `tempfile`,
  `persist` failure reason과 성공 시 uncompressed/persisted byte 수를 반환한다.
  Internal compiler는 attempt마다 `checkpoint-write-outcome.json`을 쓰므로 save가
  실패해 후속 `build-meta.json`이 없더라도 typed reason을 수집할 수 있다. 성공한
  outcome은 additive `checkpoint_write_outcome` metadata에도 같은 값으로 들어가고,
  external compiler는 `not_attempted`, 이전 metadata의 missing field도 `not_attempted`로
  읽힌다. Lane mismatch/invalid document/size/tempfile/persist와 성공 artifact를
  executable tests로 고정했으며 capture suppression은 write attempt와 계속 분리된다.
  Tex-checkpoint 61+12+21+doctest, latexd lib 238, workspace check, canonical Clippy/fmt와
  exact `00c8ee3` matrix가 green이다.
- `e4d54f5`는 여섯 번째이자 마지막 repository-local P1인 exact native release
  feature/profile gate를 닫았다. 저장소에 별도 production packaging/deployment profile이
  없었으므로 canonical native contract를 Rust `1.94.0`,
  `x86_64-unknown-linux-gnu`, Cargo default features, `--release --locked`로 명시했다.
  `scripts/check_snapshot_release_contract.py`는 toolchain/host와 `Cargo.lock`을 확인하고,
  production binary인 `latexd`에서 해석된 전체 feature graph 및 그 hash, lock hash,
  rustc 상세 버전, revision, 실제 명령을 JSON artifact로 기록한다. Serializer에 영향을
  주는 `serde_json` feature는 정확히 `default`, `raw_value`, `std`여야 하며 다른 값은
  fail-closed다. 서로 다른 두 clean target directory의 25개 fixed compact-document
  golden, release `tex-checkpoint` 61+12+21+doctest, real internal compiler의 policy/count 및
  muskip suppression→source rebuild 회귀, release/target-pinned exact `00c8ee3`
  bidirectional matrix가 모두 green이다. CI도 같은 toolchain/target을 pin하고 결과를
  `snapshot-release-contract` artifact로 보존한다. Python policy suite 31개도 green이다.

여섯 repository-local P1은 모두 닫혔다. 다음 순서는 실제 배포 artifact가 위 canonical
contract와 일치하는지 확인하고, reader fleet 선배포/rollback floor,
source-rebuild reliability, representative size/RSS, production filesystem semantics를
수집하는 외부 rollout evidence다. 이 evidence와 별도 activation review 없이는 writer를
활성화하지 않는다. 현재 source slice의
conservative dynamic-name suppression 빈도는 activation 전에 측정하고, 필요할 때만
binding-aware precision을 후속 최적화한다. 어느 단계에서도
capability-bearing state를 legacy lane에 쓰지 않으며, non-legacy state는 save 오류가
아니라 attachment suppression과 정상 source rebuild로 귀결한다.

진입 gate:
- production diff는 file/source revision, expansion,
  `ExecutedSourceSlice`, source path/span, compiler build revision을 참조하지
  않고 event `sequence`를 identity로 해석하지 않는다.
- 기존 interner-local `ControlSequenceId` lifetime과 현재 event schema v6의
  v5 reader compatibility, HMR/WASM wire, checkpoint format version을 유지한다.
- snapshot representation은 deterministic byte equality 또는 동일 version의
  decode equality를 유지하고, nested local/global assignment, `\globaldefs`,
  group unwind, snapshot/restore, continuation/replay의 Eqtb/SaveStack state,
  events, diagnostics, recovery-visible behavior가 현재 `d9cdf02` baseline과
  같다.
- 첫 batch는 production owner를 옮기지 않고 위 differential fixture와
  changed-path/added-symbol guard를 추가했다 (`2289907`, `fe6b4df`,
  `d9cdf02`). 다음 batch가 same-name global semantics를 바로잡고 공통 storage를
  추가한 뒤 owner를 이전했다 (`f66cdbf`, `c640efb`, `775cc22`). 이후 Pro
  리뷰 remediation은 projection validation, legacy open-group compatibility,
  boxed value layout, lexical front-matter policy, exhaustive oracle, malformed
  snapshot boundary와 fallible production restore를 각각 독립 rollback 단위로
  닫았다. Exact layered mixed-version matrix와 clean-commit 재검증 뒤 Pro closure
  gate도 green이다. Persisted field, command-ID lifetime, provenance,
  event/replay output은 변경하지 않았다.

이전 순서:
1. control sequence definition과 `\let` — 완료 (`775cc22`)
2. count와 arithmetic
3. dimen
4. skip — 완료; muskip — readers-first document와 dual checkpoint reader,
   legacy eligibility/suppression seam, typed runtime owner, complete in-memory
   snapshot/capability, strict legacy boundary, source allocator/alias/scalar assignment,
   arithmetic, dynamic-name capability, fresh-source rebuild, strict capability reader,
   private-policy disabled writer 완료. Writer activation은 별도 fleet/observability
   gate로 남아 있다 (`e3bec73`, `dcbee7c`, `1d29aaa`, `8d91fd3`, `a2466c7`,
   `b809c30`, `f899127`, `f02a4cd`, `6604eb7`, `2cad7c2`, `436e246`).
5. toks
6. catcode
7. mathcode/delcode
8. font/box/parameter

Mathcode/delcode 진입 계획은 Pro review
`6a7ddf11-4714-83ea-a87c-80da662df53f`의 `REVISE` 결론을 반영한다. 두
family는 assignment/SaveStack 기반은 공유하지만 capability, document state,
source activation, rollback은 분리한다. 순서는 oracle characterization → passive
strict reader → snapshot-safe dormant Eqtb → `mathcode` source activation → `delcode`
source activation이다. Source에서 도달 가능한 assignment는 current/pending state와
latent primitive owner를 snapshot이 완전하게 보존하고 raw legacy serialization 및
LegacyOnly checkpoint attachment가 fail-closed/suppress되는 단위와 동시에만 들어간다.
현재 source-normalizing math renderer는 code table을 소비하지 않으므로 이 단계는
storage/query/persistence compatibility substrate이며 math spacing, family/slot glyph,
active-mathcode 실행, delimiter selection, `\mathchar`, `\mathchardef` 실행을 포함하지
않는다.

`328859a`는 첫 characterization gate를 추가했고, 그 후속 hardening은 authoritative
target을 `pdfTeX -ini`의 TeX82 semantics로 고정한다. CI artifact
`mathcode-delcode-oracle`은 실행 binary의 전체 version, resolved path와 SHA-256,
probe source/hash, exit status, normalized observations/diagnostics를 보존한다. V1 source
character domain은 `0..=255`이며 invalid LHS는 TeX recovery에 따라 character 0으로
대체된 뒤 assignment가 계속된다. Fresh INITEX mathcode default는 digit에
`0x7000 + character`, ASCII letter에 `0x7100 + character`, 나머지 8-bit character에
character 자체를 사용한다. Delcode default는 `'.'`만 0이고 나머지는 -1이다.
Mathcode RHS는 `0..=32768`이고 `32768`은 active sentinel이며, 범위 밖 RHS는 진단 뒤
0을 저장한다. Delcode RHS는 `-2147483647..=16777215`를 그대로 보존하고 상한 초과는
진단 뒤 0을 저장한다. Decimal/octal/hex/backtick character scanning, optional `=`,
`\the`와 `\number`, local/global/nested/positive·negative `\globaldefs`, 256-entry full
default table을 oracle이 검사한다. `\mathchardef`는 32767까지이고 32768은 진단 뒤
0-valued meaning을 만들며, 별도 control-sequence meaning migration으로 남긴다.

Passive-reader와 dormant-owner 단계도 완료됐다. Versioned document는
`eqtb.mathcode.table-v1`과 `eqtb.delcode.table-v1`을 서로 독립된 capability/state로
읽고 쓰며, scope depth와 정확히 같은 root-plus-group layer, layer별 오름차순 unique
8-bit character, 위 V1 value domain을 엄격히 검증한다. Eqtb의 typed owner는 암묵적
fresh default를 펼치지 않고 명시적 root/local assignment와 SaveStack pending restore를
투영한다. 복원은 이 layer를 root-to-leaf로 다시 할당하므로 열린 group을 종료했을 때
이전 값 또는 암묵 default로 정확히 되감긴다. Capability-bearing raw legacy write는
계속 fail-closed이고 checkpoint semantic hash는 두 table의 실제 state를 포함한다.

Mathcode source activation도 완료됐다. `\mathcode` assignment과
`\the\mathcode`/`\number\mathcode` query는 8/10/16진수와 backtick character,
optional `=`, active sentinel 32768, local/global/nested/`\globaldefs`를 위 계약대로
처리한다. 범위 밖 character는 진단 뒤 0으로 복구하고, 범위 밖
RHS는 진단 뒤 mathcode 0을 저장한다. 실행 대기 `\mathcode` token을
가진 macro, token register, hook, continuation, module option도 capability를 파생한다.
아직 token화되지 않은 serialized character source는 `mathcode`와 동적 control-sequence
구성 primitive 흔적을 보수적으로 검사한다. Primitive alias는 ordinal이 아니라 안정적인
`"mathcode"` 이름으로 직렬화되므로 이전 reader는 unknown primitive를 엄격히 거부한다.
Source-created state는 versioned document로 계층 복원되며 production LegacyOnly
checkpoint에서는 attachment를 fail-closed suppress하여 source rebuild 경로를
유지한다. Checkpoint bundle의 VM semantic epoch도 함께 올렸다. Epoch 1은 epoch 장치만 먼저
도입한 `79b6515`가 이미 발행했으므로 mathcode activation은 epoch 2를 사용하고,
epoch가 없거나 1인 과거 bundle은 inspection용 load는 가능하지만 reuse에서는
`Unreadable` miss가 된다. 이 primitive 또는 공용 radix scanner 의미를 rollback할
때도 과거 epoch로 되돌리지 않고 현재 accepted epoch보다 큰 새 epoch를 발행하며, 기존 bundle을
disable/purge/isolate한 뒤에만 reuse를 허용한다. 현재 Mouth는 `^^` translation이나
superscript remap을 수행하지 않으므로 `\math^^63ode`가 mathcode에 도달하지 않는다는
resume regression을 고정했다. 미래 lexer가 alternate spelling을 지원하면 capability
분류와 fail-closed attachment suppression을 같은 변경 단위에서 함께 갱신해야 한다.
Source activation pre-commit Pro review
`6a7df349-1a08-83e8-9fa2-781ed76f57eb`의 `REVISE` 항목 가운데 historical reuse,
stable primitive wire, hidden restorable owner, restore/reassign/unwind와 non-goal
guard를 이 단위에서 해소했다. Remediation review
`6a7e8140-ef6c-83ee-b331-bdf5c4c77f87`에서 지적한 이미 발행된 epoch 1 충돌,
serialized CharacterSource lexical boundary, source-only latent production suppression도
epoch 2와 최종 regression matrix로 보완했다.

Delcode source activation도 별도 rollback 단위로 완료됐다. `\delcode` assignment과
`\the\delcode`/`\number\delcode` query는 fresh default (`'.'`만 0, 나머지 -1),
-2147483647..=16777215 value domain, 음수·8/10/16진수·backtick character,
optional `=`, local/global/nested/`\globaldefs`를 oracle과 동일하게 처리한다. 범위 밖
character는 진단 뒤 character 0으로 복구하고, 범위 밖 RHS는 진단 뒤 delcode 0을
저장한다. Stable primitive wire name, explicit redefinition 우선순위, hidden scope,
macro/token-register/hook/continuation/module-option owner, CharacterSource latent command,
versioned restore/reassign/unwind를 독립 regression으로 고정했다. Production LegacyOnly
checkpoint는 materialized state와 latent CharacterSource 모두에서 preamble/shipout/input
attachment를 suppress한다. Delcode activation은 이미 발행된 mathcode epoch 2와 의미가
다르므로 checkpoint VM semantic epoch 3을 사용하고 epoch 2 이하를 reuse에서 거부한다.
이제 두 primitive나 공용 scanner 의미를 rollback할 때는 epoch 4 이상을 발행하고 기존
bundle을 disable/purge/isolate해야 한다. 현재 Mouth가 `^^` translation을 지원하지 않아
`\del^^63ode`가 delcode state에 도달하지 않는 경계도 resume regression으로 고정했다.
Mathcode assignment은 delcode를, delcode assignment은 mathcode나 rendering 의미를
활성화하지 않는다. Pre-commit Pro review
`6a7e9728-8784-83e8-9411-95010e38a47c`는 composed dynamic builder와 primitive
중간 input-boundary snapshot 증거가 부족하다는 `REVISE`를 냈다. Alias된 `\csname`과
개별 character token으로 조립한 `delcode` continuation은 실행 전부터 mathcode와
delcode의 독립 capability를 모두 파생하고, versioned restore 뒤 실제 delcode assignment를
수행하며 모든 LegacyOnly checkpoint category를 suppress한다. 반면 포함 파일이
delcode assignment/query scanner 중간에서 끝나는 경우에는 primitive call stack을
직렬화할 수 없다는 실제 반례가 재현됐다. VM은 이제 한 token의 실행 중 module-end를
통과하면 exit boundary/trace만 기록하고 exit checkpoint snapshot은 만들지 않으며,
다음 안전한 checkpoint에서만 재사용 상태를 캡처한다. Epoch absent/1/2뿐 아니라 future
epoch도 reuse에서 거부한다. 현재 name constructor는 `csname`/`ifcsname`/`@nameuse`이고
character retokenizer인 `scantokens`는 구현돼 있지 않다.

다음 M13.3 assignment class는 integer parameter로 정했고, 첫 vertical slice는
`\tolerance` 하나로 제한한다. 계획 Pro review
`6a7ead2b-52e8-83e8-bd82-cbb09dc355f4`는 full TeX82 parameter set, 기존
alias-backed 세 parameter, box, font 순서 대신 이 단일 slice를 권고하는
`REVISE`(confidence 0.91)를 반환했다. `endlinechar -> \count250`,
`globaldefs -> \count251`, `escapechar -> \count252`와 그 consumer는 legacy snapshot
shape와 현재 실행 의미의 일부이므로 이번 migration에서 변경하지 않는다.

첫 characterization 단위는 production Eqtb/Primitive/snapshot/epoch를 바꾸지 않는다.
`scripts/check_tolerance_oracle.py`가 pdfTeX INITEX binary path/version/SHA-256,
probe source/hash, normalized observation/diagnostic, exit status를 CI
`tolerance-oracle` artifact로 보존한다. Fresh default 10000, local/global/positive·negative
`\globaldefs`, optional `=`, repeated sign, 8/10/16진수와 backtick character,
`\the`/`\number`/`\ifnum`, `\advance`/`\multiply`/`\divide`,
`\afterassignment`, primitive alias와 explicit local redefinition을 고정한다. Direct
numeric scan은 magnitude 2147483647에서 `Number too big`으로 clamp하고,
missing number는 0으로 복구한다. Addition은 signed 32-bit boundary에서 진단 없이
wrap하지만 multiplication overflow와 divide-by-zero는 `Arithmetic overflow` 뒤 기존
값을 보존한다. Arithmetic으로 만든 `i32::MIN`을 -1로 나누면 현재 pdfTeX binary가
SIGFPE로 종료하므로 이를 compatibility 목표로 만들지 않고 `ARCH-015`에 explicit
panic-free recovery decision으로 기록했다. Characterization 시점의 VM은
`\tolerance`를 계속 undefined로 유지한다.

Passive DTO gate는 `eqtb.integer-parameter-state.v1`을 실행 지원과 분리해
구조적으로만 읽는다. `VM_SNAPSHOT_DOCUMENT_READABLE_CAPABILITIES`는 기존 네
실행 capability에 이 capability를 더하지만,
`VM_SNAPSHOT_DOCUMENT_SUPPORTED_CAPABILITIES`는 기존 네 항목을 그대로 유지한다.
따라서 canonical `"tolerance"`/signed 32-bit 값과 legacy scope depth에 정확히 맞는
비어 있지 않은 layered state만 decode되며, unknown/duplicate/out-of-order ID,
unknown field, empty state, capability-state 불일치는 거부된다. 읽힌 DTO는 inspection
중 보존되지만 legacy serialization, versioned document rewrite, VM restore는 실패하고
checkpoint attachment도 replay-unsafe다. Capability-free fresh snapshot의 exact legacy
bytes, document schema 1, semantic capture schema, checkpoint epoch 3은 바뀌지 않았다.
다음 dormant-owner gate가 layered restore/hash를 제공할 때만 이 capability를 writable
지원 목록으로 승격한다.

Dormant-owner gate는 이 승격을 완료했다. `EqKey::IntegerParameter(Tolerance)`와
별도 integer-parameter value가 공통 Eqtb/SaveStack을 사용하며, root owner가 없으면
wire contract default 10000을 가상으로 읽는다. Root/global 10000은 restore record를
전부 취소하고 owner를 제거하지만 local 10000은 level과 prior presence를 보존한다.
Snapshot projection은 base-to-inner sparse layer를 만들고, versioned restore는 모든
layer를 먼저 검증한 뒤 mathcode/delcode/integer owner가 공유하는 group lattice를 한 번만
재구성한다. `eqtb.integer-parameter-state.v1`은 이제 executable/writable VM document
capability지만 production checkpoint writer는 계속 `LegacyOnly`라 attachment 전체를
suppress한다. Raw legacy serialization은 capability-bearing state를 계속 거부한다.

V1 wire contract는 ID set 정확히 `{ "tolerance" }`, omitted root default 정확히 10000,
signed `i32`, root-default encoding 금지로 동결했다. 다른 integer parameter나 default
변경은 V2 또는 별도 capability가 필요하다. Dormant gate가 생성한 artifact가 외부로
나간 뒤의 rollback은 source/generation만 disable할 수 있고 V1 parse/rewrite/restore는
유지해야 한다. Passive base `de31bab`의 integer state는 parse-only였고 rewrite/restore와
replay를 명시적으로 거부했으므로 semantic fingerprint의 새 integer domain은 이전
실행 가능 input의 digest를 바꾸지 않는 supported-domain 확장이다.

G3 Pro review `6a7ebd9a-5fc4-83ee-9e67-d168e72692b0`는 `REVISE`
(confidence 0.87)로 direct live-owner oracle, nested global cancellation, mixed-owner
lattice, output atomicity, frozen wire/hash contract 증거를 요구했다. Remediation은 private
value/presence/level을 각 unwind 뒤 확인하고, global default/nondefault가 모든 restore를
취소함을 고정하며, 세 nonlegacy owner의 일곱 nonempty 조합과 empty middle group을
검증한다. Depth 0–8의 canonical sparse matrix는 모델 기반 restore/project/unwind를
전수 검사하고, malformed rewrite와 raw legacy refusal은 prefilled sink를 한 byte도
바꾸지 않으며, integer state hash의 layer/default/root golden vector를 고정한다.
최종 gate는 workspace smoke 758/758을 포함한 전체 `cargo test --workspace`,
workspace clippy, 52개 Python policy/oracle test를 모두 통과했다.

Passive DTO와 source-unreachable typed Eqtb/SaveStack owner에 이어 `\tolerance`
source activation gate도 완료됐다. `Primitive::IntegerParameter(Tolerance)`가 builtin과
`\let` alias에 같은 stable wire name `"tolerance"`를 사용하며, 직접 assignment,
`\the`/`\number`/`\ifnum`, local/global/`\globaldefs`, `\afterassignment`를 공통
Eqtb owner에 연결한다. Tolerance 전용 TeX82 scan policy는 optional equals, 반복 부호,
decimal/octal/hex/backtick, magnitude 2147483647 clamp와 missing-number zero recovery를
고정하고, 숫자 뒤 space는 streaming mouth가 다음 token을 과거 catcode로 미리 읽지
않도록 정확히 한 token만 소비한다. 기존 consumer는 legacy policy를 유지하므로
delcode의 직접 `-2147483648` table-range recovery와 과거 standalone VM document replay
의미는 바뀌지 않는다.

Arithmetic lvalue는 TeX82 관찰대로 `\advance`를 signed 32-bit wrapping addition으로,
`\multiply`와 `\divide`를 checked operation으로 실행한다. Overflow, zero divisor,
arithmetic-created `i32::MIN / -1`은 모두 `Arithmetic overflow` 진단 후 기존 owner와
`\afterassignment` 흐름을 보존하므로 `ARCH-015`의 host-panic 경계도 닫혔다. Source
scan에서 internal `i32::MIN`에 홀수 negative sign을 적용하면 `Number too big` 뒤
`i32::MAX`로 clamp하고, 짝수 sign은 원값을 보존해 build profile과 무관하게 동작한다.
state, hidden outer-scope alias/macro, token register, aftergroup/afterassignment,
end-document/source-end hook, module option, continuation token/CharacterSource, aliased
`csname`/`ifcsname`/`@nameuse`를 포함한 latent owner가
`eqtb.integer-parameter-state.v1`을 요구한다. Versioned restore와 group unwind가 source
state에도 적용되고, production `LegacyOnly` writer는 preamble/page/input-boundary 모든
attachment를 suppress한다. Checkpoint VM semantic epoch는 4로 올라가 epoch 3 이하를
reuse에서 거부한다. Paragraph line-breaking이 tolerance를 소비하는 의미, 다른
parameter, font/box, public versioned checkpoint writer는 이 slice의 non-goal로 남는다.

Source-activation Pro review `6a7ed799-ccac-83ee-8076-22c34e6b9396`는 `REVISE`
(confidence 0.91)로 shared scanner의 standalone-document version 경계, internal
`i32::MIN` sign, raw `^^` source, 실패 산술 owner 불변성, mixed checkpoint category를
지적했다. Remediation은 tolerance-local scan policy와 legacy delcode document replay,
MIN sign/hook/token order, virtual/local-default sparse owner 불변성, builtin existence,
root/local default materialization을 고정했다. 현재 Mouth는 `^^` preprocessing을 하지
않아 direct encoded spelling은 실행 불가·legacy-safe이고, dynamic case는
`\endcsname`의 conservative substring 때문에 versioned-only다. Checkpoint attachment는
bundle-global transaction이 아니라 boundary별 독립 replay-safety 계약이므로 mixed
safe/unsafe 순서에서 안전한 boundary만 attachment를 유지하는 wire 결과를 고정했다.
최종 remediation gate는 758/758 smoke를 포함한 전체 workspace test, canonical workspace
clippy, 53개 Python migration/release/policy/oracle test, rustfmt와 diff check를 모두
통과했다.

다음 integer-parameter batch의 characterization gate는 layout 알고리즘이 아직 소비하지
않는 18개 이름으로 범위를 고정한다: `adjdemerits`, `binoppenalty`, `brokenpenalty`,
`clubpenalty`, `displaywidowpenalty`, `doublehyphendemerits`, `exhyphenpenalty`,
`finalhyphendemerits`, `hangafter`, `hyphenpenalty`, `interlinepenalty`, `linepenalty`,
`looseness`, `postdisplaypenalty`, `predisplaypenalty`, `pretolerance`, `relpenalty`,
`widowpenalty`. `scripts/check_layout_integer_parameters_oracle.py`는 pdfTeX INITEX
binary path/version/SHA-256과 probe source/hash, normalized observation/diagnostic,
exit status를 CI `layout-integer-parameters-oracle` artifact로 보존한다. Fresh default는
`hangafter=1`이고 나머지는 모두 0이다. 모든 이름의 local assignment/unwind와 direct
numeric domain을 검사하고, representative `pretolerance`로 global/`globaldefs`,
radix/backtick/repeated-sign scan, query/conditional, arithmetic, `afterassignment`, alias와
explicit redefinition, overflow/missing-number recovery를 tolerance와 같은 TeX82 계약으로
고정한다. 이 gate는 planned source set만 기록하며 Eqtb/Primitive/snapshot capability나
checkpoint epoch를 바꾸지 않는다. 동결된 tolerance V1 ID 집합에는 이름을 추가하지
않고, 다음 passive-reader gate에서 별도 capability의 정확한 wire 경계를 먼저 정한다.

그 passive-reader gate는 `eqtb.layout-integer-parameter-state.v1`을 tolerance 전용
`eqtb.integer-parameter-state.v1`과 분리해 추가했다. Wire ID 집합은 characterization의
18개 이름과 정확히 같고, 값은 signed `i32`, `hangafter` root default는 1, 나머지 root
default는 0이며 모두 wire에서 생략한다. Layer 수는 legacy control-sequence scope depth와
정확히 같아야 하고, state는 비어 있을 수 없으며 각 layer의 ID는 canonical 순서로
strictly increasing이어야 한다. Unknown/future ID, duplicate/out-of-order ID, unknown
field, out-of-domain integer, redundant root default, capability-state 불일치는 runtime
mutation 전에 거부된다.

새 capability는 readable 목록에만 있고 executable/writable supported 목록에는 없다.
따라서 valid document는 inspection에서 DTO를 보존하지만 raw legacy serialization,
versioned rewrite, `Vm::try_restore_document`를 모두 fail-closed하며 prefilled writer와
non-empty interner를 바꾸지 않는다. 수동 versioned checkpoint attachment는 inspection에
남지만 replay-unsafe이고, production `LegacyOnly` capture는 constructed passive state도
attachment 없이 source rebuild로 보낸다. Capability-free snapshot의 exact legacy shape,
tolerance V1 contract, source primitive set, checkpoint semantic epoch 4는 그대로다. 다음
dormant-owner gate가 lossless project/restore/unwind와 semantic hash를 제공할 때만 이
capability를 supported 목록으로 승격한다.

Dormant-owner gate는 이 승격을 완료했다. 별도
`EqKey::LayoutIntegerParameter(LayoutIntegerParameterId)`가 tolerance V1 enum을
확장하지 않고 공통 Eqtb/SaveStack의 save-once/global-cancellation 경로를 사용한다.
18개 fresh 값은 wire default를 가상으로 읽고 owner를 만들지 않는다. Root/global
default assignment은 pending restore를 모두 취소하고 entry를 제거하지만 local default는
현재 level과 이전 presence를 보존한다. Snapshot projection은 ID canonical 순서의 sparse
root-to-inner layer를 만들고, versioned restore는 mathcode/delcode/tolerance/layout state가
공유하는 control-sequence group lattice를 한 번만 재구성한다. Mixed four-owner restore,
15개 non-legacy owner presence mask, inner/outer unwind와 root/local/default owner가
exact projection으로 되돌아오는 회귀를 고정했다. 독립 reference model은 18개 ID 전체를
depth 0..=8에서 default/nondefault/negative/`i32::{MIN,MAX}`, repeated local write,
same-parent write, empty group, global cancellation과 stepwise unwind에 대조한다. Tolerance와
layout family가 같은 numeric value를 가져도 서로 alias되지 않고 각 family의 ID를 다른
wire field가 거부한다.

이 capability는 이제 versioned document의 executable/writable supported 목록에도 있고
decode→rewrite→decode 및 restore→project가 lossless다. Malformed root default와
capability mismatch는 prefilled output을 바꾸지 않는다. Checkpoint semantic fingerprint는
`eqtb.layout-integer-parameter-state.v1` family domain과 canonical JSON의 fixed-width `u64`
length/payload를 포함하며 root/local/depth/value/default/ID 및 tolerance와 같은 numeric
payload 차이를 구분하는 golden vector를 고정했다. Capability declaration은 `BTreeSet`
membership이라 입력 중복과 순서는 canonical sorted unique output으로 정규화하지만 raw
state member 중복은 value collapse 전에 거부한다.

`checkpoint_is_replay_safe`는 attachment snapshot에서 complete semantic hash를 다시
계산해 `meta.vm_state_hash`와 비교하고 그 hash로 `checkpoint_id`도 다시 계산한다. 따라서
passive-reader 시절 epoch 4 checkpoint에 layout attachment만 수동 삽입해도 지원 목록
승격만으로 replay-safe가 되지 않으며, 현재 hash와 ID로 명시적으로 rekey한 attachment만
허용된다. 이 identity 검증 때문에 dormant gate에서는 epoch 4를 유지한다. Production
writer는 계속 `LegacyOnly`이므로 local default를 포함한 layout owner가 있으면 attachment를
억제한다. Attachment가 없는 checkpoint는 `checkpoint_is_replay_safe`와 compiler의
`replay_checkpoint_from_stored`에서 선택되지 않으므로 그 지점부터 primitive-free source를
재생하지 않고, 다음 compile은 checkpoint를 사용하지 않는 full source execution으로
돌아간다. Source-unreachable root layout owner를 production capture한 실제 compiler 소비
회귀가 이 fail-closed 경계를 고정한다. Restored owner가 완전히 unwind되면 legacy
attachment eligibility가 돌아온다. Deepest invalid layout owner와 그 뒤의 unknown
primitive도 VM construction 전에 거부되어 non-empty interner의 길이와 기존 ID 해석을
바꾸지 않는다. 성공적인 typed restore 뒤에도 18개 source 이름 전체가 undefined임을
별도 회귀로 확인하며, owner assignment API는 `pub(crate)`이고 restore 외 production
call site가 없다.

Hash/ID 검증은 canonical snapshot의 self-consistent semantic identity를 확인할 뿐
provenance authentication이나 wire-byte integrity가 아니다. Rekey 뒤 semantic state
mutation은 거부되지만 duplicate capability, JSON whitespace/order처럼 계약상 같은
상태로 canonicalize되는 bytes는 같은 identity를 가질 수 있다. 현재 closed capability
vocabulary 뒤 새 family를 추가할 때는 capability sequence/family framing injectivity를
exhaustive test로 증명하거나 total-length/terminator를 넣은 새 domain/epoch를 검토한다.

Dormant-owner Pro remediation review
`6a7f3d84-99b4-83e9-9ecd-e7a79283d9f2`는 VM owner, shared lattice, restore
atomicity, family isolation, hash framing, epoch-4 revalidation과 rollback ratchet을
closed로 판정하고, source-unreachable owner의 suppressed checkpoint가 production에서
실제로 재생되지 않는 증거만 추가로 요구했다. 실제 compiler 경로는 attachment 없는
checkpoint를 `replay_checkpoint_from_stored`에서 거부하며, root nondefault owner의
production capture 회귀가 이 경계를 고정한다. Candidate 전체
`cargo test --workspace --quiet`(758-test smoke 포함), Python policy/oracle 60개,
canonical workspace Clippy, `cargo fmt --all -- --check`와 diff check가 green이다.

이 supported versioned-document API는 source activation 전이라도 compatibility ratchet이다.
배포 뒤 rollback은 capability의 parse/rewrite/hash/restore를 제거하거나 의미를 바꾸면 안
되고, 필요하면 새 source generation과 checkpoint admission만 disable해야 한다. Raw legacy
wire, tolerance V1 ID 집합, source primitive set과 checkpoint epoch 4는 바뀌지 않았고 18개
source 이름은 계속 undefined다. 다음 gate에서 source activation, 모든 latent owner
capability와 epoch 전환을 한 rollback 단위로 처리한다.

그 source-activation gate는 이제 하나의 rollback 단위로 완료됐다.
`Primitive::IntegerParameter(IntegerParameterCommand::Layout(...))`가 18개 이름을 builtin
lookup, `\let` alias의 안정된 canonical primitive 이름, direct assignment/query,
`\advance`/`\multiply`/`\divide` lvalue와 integer expression에 연결한다. Numeric scan,
`global`/`globaldefs`, group unwind, `afterassignment`, overflow/missing-number recovery는 기존
TeX82 tolerance 경로를 공유하지만 Eqtb 읽기/쓰기는 별도 layout owner를 사용한다. 따라서
source default assignment은 root에서 계속 sparse하고 local default만 owner를 만들며,
source에서 만든 nested state도 versioned restore 뒤 재할당, unwind, global cancellation을
그대로 보존한다. `hangafter=1`, 나머지 17개=0의 characterization default는 바뀌지
않았고 현재 layout/line-breaking 알고리즘은 아직 이 값을 소비하지 않는다.

Capability derivation은 모든 control-sequence scope layer의 macro parameter/default/body,
primitive alias와 token, token register, aftergroup, afterassignment, end-document hook,
continuation token/character source, source end hook, declared/default module option을 검사한다.
Materialized owner만 있으면 기존 `eqtb.layout-integer-parameter-state.v1`을 요구하지만,
tokenized source reference와 primitive alias는 별도
`primitive.layout-integer-parameter-command.v1`과 state capability를 함께 요구한다. 따라서
dormant-reader 문서의 latent layout token이 새 command capability 없이 들어오면 strict
derived-capability equality에서 실행 전에 거부되고, 이전 reader는 새 capability 자체를
unsupported로 거부한다. Command capability만 있고 owner가 없는 열린 group을 restore할 때도
complete Eqtb group lattice를 만들므로 restore 뒤 alias를 통한 첫 local assignment가 정확히
unwind된다.

Raw `CharacterSource`의 TeX control-word 경계는 mutable catcode 때문에 ASCII 문자 경계로
증명할 수 없다. 이 경로는 canonical 이름 substring을 경계 없이 보수적으로 분류한다.
따라서 tokenized `pretolerance`는 layout command/state만 요구하지만 raw `pretolerance`는
`tolerance` 가능성까지 포함해 두 family를 요구하며 attachment를 fail-closed한다. ASCII
letter를 space delimiter나 alternate escape로 바꿔 `hangafter`를 실행하는 fixture가 이
결정을 실제 restore/resume 실행과 대조한다. `csname`/`ifcsname`/`@nameuse`와 그 alias도
동적 이름 생성 때문에 두 family를 모두 요구한다. Hidden outer-scope alias/macro, split
module assignment/query와 모든 pending owner가 versioned-only 경계를 유지하는 회귀로
고정됐다.

이 분류는 현재 executable Mouth 의미만 대상으로 한다. `Mouth::peek_normalized`는
CR/CRLF만 newline으로 정규화하고 catcode-7 superscript character를 `^^`/hex/one-character
형태로 치환하지 않는다. `!`를 실제 `CatCode::Superscript`로 저장한 뒤 raw
`\hang!!61fter=7`을 legacy shape로 serialize/restore/resume하는 회귀는 `\hang` undefined
진단, layout capability/owner 부재와 `hangafter=1` 유지를 함께 고정한다. 따라서 이
spelling은 현재 layout command에 도달하지 않으며 speculative 분류로 checkpoint를
불필요하게 suppress하지 않는다. 향후 superscript translation을 구현할 때는 이 negative
regression을 먼저 RED로 만들고 raw-source capability derivation, snapshot compatibility,
checkpoint epoch와 rollback 문서를 같은 semantic activation에서 갱신해야 한다.

Production writer는 계속 `LegacyOnly`다. Source-created owner뿐 아니라 상태가 아직 없는
latent macro와 pending character source도 preamble/page/input-boundary attachment를 각각
suppress하며, attachment 없는 checkpoint는 compiler replay 후보가 아니다. Source 의미가
epoch-4 dormant regime과 달라졌으므로 checkpoint VM semantic epoch는 5로 올라갔고 epoch 4
이하와 epoch 6 이상의 future generation은 inspection 가능 여부와 별개로 reuse miss다.
Production compiler 회귀는 source-created state와 owner 없는 latent macro의 attachment가
각각 제거되고 `replay_checkpoint_from_stored`가 둘 다 거부함을 고정한다. 이 활성화를
rollback하거나 의미를 바꾸는 후속 배포는 5로 낮추지 말고 epoch 6 이상을 발행해야 한다.
Supported versioned document의 state/command capability parse/rewrite/hash/restore
compatibility ratchet도 계속 유지한다.

Source-activation Pro review `6a7f5422-6a50-83e8-8adb-e5a9d12dc8f3`는 처음에
state capability와 새 command 의미의 version 분리, mutable-catcode raw source의
fail-closed 분류, source-created persistence와 production replay 증거, 전체 validation을
요구했다. Remediation은 별도 command capability, strict declared/derived equality,
owner-free latent command의 complete Eqtb lattice, catcode differential, mixed-family
restore/cancellation, 실제 compiler suppression/replay 거부와 epoch-5 matrix로 이를 닫았다.
후속 review `6a8029d7-ada8-83e8-a5b9-0f8c57833957`는 그 항목들을 모두 resolved로
판정하면서 TeX82 superscript translation 가설 하나만 `REVISE`로 남겼다. 저장소의 실제
Mouth 경계와 custom catcode-7 serialized/resumed regression을 제시한 closure review
`6a802f1b-c3d8-83e8-839d-eb656a9bf6a8`는 current classifier 유지와 commit/push를
`APPROVE`했다.

최종 activation code는 `cargo test --workspace --quiet` 전체를 통과했다. 여기에는
239개 latexd lib test, 2741.17초의 758/758 compiler integration test, 674/674 VM lib와
모든 checkpoint/VM integration target이 포함된다. 이후 추가한 proof-only superscript
회귀를 포함한 layout runtime target은 19/19이고 lexer 11/11, tolerance encoded-source
경계도 green이다. Python migration/release/policy/oracle 60/60, `pdftex -ini` layout
integer oracle, canonical workspace Clippy, rustfmt와 diff check도 green이다.

다음 M13.3 assignment owner는 Pro plan review
`6a807f92-8c54-83e8-8e47-21f683454768`가 승인한 단일 dimension parameter
`\hangindent` characterization으로 제한한다. 첫 gate는 production Eqtb/command/
snapshot/checkpoint/epoch를 바꾸지 않고, `scripts/check_hangindent_oracle.py`가
15개 케이스를 native `\hangindent`와 native `\dimen0` 각각의 독립
`pdftex -ini` process에서 비교한다. CI `hangindent-oracle` artifact는 binary
path/version/SHA-256, 각 source/hash, raw output, normalized diagnostic/observation,
exit status, locale/timezone과 `cmr10.tfm` lookup/resolved path/SHA-256 및 TEXMF
search configuration을 보존하고 30개 process가 모두 실행됐음을 검사한다. 이 정확한
oracle mode와 matrix 안에서 두 native owner는 모든 케이스에서 같지만,
현재 VM `\dimen0`는 optional equals, repeated signs, fractional-sp rounding,
physical/`em`/`ex`/`true` unit, `\number`, overflow/recovery에서 그대로 공유할 수
없는 차이가 확인됐다. `\dimexpr`는 TeX82 INITEX target과 현재 VM 모두에서
제외한다. 정확한 결정표와 Gate-1 조건은
`docs/m13-3-dp1-hangindent.md`에 고정했다.

Gate-1 Pro review `6a80898e-c504-83ee-ae9a-aa487dd8e8f3`는 0.87 confidence의
`PROCEED`를 반환하되 state와 command 계약을 수정했다. State V1 durable domain은
direct scanner의 ±1,073,741,823sp가 아니라 arithmetic wrap으로 도달 가능한 전체
signed `i32`다. Command V1은 실행/query/arithmetic semantics가 아니라 passive
command identity와 `DimensionParameterId::HangIndent` owner linkage만 동결한다.
Layer grammar는 `snapshot.rs:VmLayoutIntegerParameterStateV1::validate`의 full scope
lattice, root-default elision, local-default preservation, per-layer strict ID order를
그대로 재사용하고 ID는 neutral `dimension_parameter.rs`에 둔다.

구현 순서는 state와 command capability를 함께 passive contract로 동결 → source에서
도달 불가능한 in-memory owner → state persistence/hash promotion → parameter-local
scanner/arithmetic/recovery와 source activation+epoch 6의 atomic commit이다. 첫 W0
단계는 완료됐다. `eqtb.dimension-parameter-state.v1`과
`primitive.dimension-parameter-command.v1`은 readable 목록에만 있고 supported
목록에는 없으며, strict decoder는 full-`i32` typed state와 resolved primitive
identity/owner linkage만 inspect할 수 있다. Capability exact equality, raw duplicate
member, canonical layer grammar, local-zero shadow, legacy/document write-before-byte
rejection, restore-before-mutation rejection을 contract test로 고정했다.

W0 implementation Pro review `6a80926f-ab9c-83ee-9115-c0186392de93`는 처음
`REVISE`(confidence 0.91)를 반환했다. 두 blocker를 수용해 neutral enum과 독립적인
`SNAPSHOT_V1_ALLOWED_IDS` 검증 및 exact command-v1 name classifier를 추가했고,
command-only/direct restore도 generic `UnknownPrimitive`에 기대지 않고 typed
`UnsupportedDimensionParameterCommand`로 mutation 전에 닫았다. State+command는
state 오류가 먼저인 deterministic priority를 유지한다. 보강된 12개 target test는
future-like ID/name 비확장, direct/combined restore atomicity, nested duplicate JSON,
semantic-data-model canonicality, unresolved macro/name 비분류와 legacy byte projection도
검사한다.

Closure review `6a809a1d-a964-83e8-bfd7-a20f038f4a6d`는 blocker 1~3이 모두
닫혔다며 `APPROVE`(confidence 0.94)를 반환했다. Raw state spelling도 `parindent`,
`hsize`, `HangIndent`, `hang-indent`를 거부하도록 같은 malformed matrix를 보강했다.
W0는 이 단위로 commit할 수 있고, W1 진입 전 post-change full workspace suite를
추가 gate로 둔다.

나머지 review gate는 실제 inventory로 판정했다. 직렬화된 `SnapshotMeaning` carrier는
`LegacyVmSnapshotV1.scopes` 하나뿐이라 현재 visitor 범위가 exhaustive하고,
capability header는 기존 `BTreeSet` membership contract가 duplicate/noncanonical order를
받아 canonical rewrite하도록 이미 별도 회귀로 고정돼 있으므로 W0에서 grammar를
소급 변경하지 않는다. Checkpoint epoch 상수는 5이고 dimension attachment용 hash framing은
추가하지 않았다. Production snapshot은 capability-free legacy projection을 유지하며,
passive snapshot은 lane suppression과 restore preflight 때문에 restorable hash/state로
승격되지 않는다.

W0의 `DimensionParameterId`와 raw scaled-point DTO는 neutral
`dimension_parameter.rs`에만 있고, `\hangindent`는 여전히 builtin/Eqtb owner/source
registry/consumer가 아니다. Snapshot capture는 attachment를 만들지 않으며 writer,
runtime application, state hash와 epoch 5도 그대로다. Physical/current-font/true-unit
정책과 error token/hook 순서는 passive identity의 일부가 아니며 source activation
전 별도 gate에서 닫는다.

W1 source-unreachable in-memory owner도 완료했다. Runtime storage는 wire V1 layer
DTO를 재사용하지 않고 `EqKey::DimensionParameter`와
`EqValue::DimensionParameter(RawDimensionSp)`를 두어 neutral typed ID/raw scalar만
공유한다. Root/global zero는 sparse default로 제거하고 local zero shadow는 보존하며,
공통 SaveStack의 save-once/unwind와 global pending-restore cancellation을 그대로
사용한다. Crate-private API뿐이라 source/builtin/`Primitive`/snapshot attachment/
restore/writer/hash frame에는 아직 연결되지 않는다.

W1 implementation Pro review `6a80ab98-2970-83ee-b698-1ca9ad642367`는 production
storage design을 승인하면서 evidence 보강을 요구해 `REVISE`(confidence 0.95)를
반환했다. 이에 group depth 2와 trace length 5 이하의 모든 유효 begin/end 및
local/global `{-1, 0, 1}` assignment trace를 독립 reference model과 대조하고, 완전한
unwind까지 effective value와 exact owner/level을 검증했다. 또한 private owner mutation
전후 전체 `VmSnapshot`과 serialized `VmSnapshotDocument` bytes가 같고 두 dimension
capability가 파생되지 않음을 고정했다. Eqtb enum carrier와 새 symbol의 static inventory도
serialized/hash carrier, production caller, attachment/writer/restore/hash frame이 없음을
확인했다.

Post-remediation `tex-vm`/`tex-checkpoint`, canonical workspace Clippy, rustfmt와 diff
check가 green이고, clean full workspace도 239개 latexd lib, 4509.05초의 758/758
compiler integration, 678/678 VM lib 및 모든 checkpoint/VM integration target을
통과했다. 명시적으로 ignored인 대형 arXiv manual/nightly test만 실행 대상 밖이다.
따라서 production snapshot/hash bytes와 epoch 5는 그대로다. 다음 구현 단위 W2는
source-unreachable 상태에서 state persistence와 semantic hash만 승격한다. W3가
parameter-local scanner/arithmetic/recovery, source activation과 epoch 6을 atomic하게
맡으며 현재 register dimension scanner를 그대로 재사용하지 않는다.

W1 closure Pro review `6a882770-9888-83ee-bba3-77d54be82343`는 confidence
0.96으로 `APPROVE`하고 추가 production 변경 없이 독립 commit/push와 별도 W2 진입을
승인했다. 낮은 residual risk는 future generic Eqtb enum consumer의 accidental
coupling이므로 W2/W3 review에서 exact `EqKey`/`EqValue` carrier audit와 explicit
snapshot projection을 반복한다.

W2 state persistence와 semantic hash promotion도 source-unreachable 단위로
구현했다. Eqtb/SaveStack 상태는 `VmDimensionParameterStateV1`의 full scope lattice로
projection되어 root zero는 생략하고 local zero shadow는 보존한다. `Vm::snapshot`이 이
attachment를 capture하며 versioned document writer와 restore가 state capability만
지원한다. Restore는 전체 validate/preflight 뒤 기존 typed assignment 경로로 root-to-leaf
owner chain을 재구축한다. Command capability는 계속 readable-only라 latent
`hangindent` primitive identity는 write/restore 전에 typed unsupported-command 오류로
거부된다. Legacy snapshot wire도 capability-bearing state를 byte emission 전에 거부한다.

Checkpoint semantic hash는 기존 지원 상태의 complete fingerprint v1을 그대로 보존하고,
dimension state가 실제로 붙은 snapshot만 명시적 complete fingerprint v2 도메인으로
rekey한다. v2는 `eqtb.dimension-parameter-state.v1\0` family tag, fixed-width little-endian
`u64` length와 typed DTO의 canonical JSON bytes를 포함한다. Root owner, local zero owner,
changed local value의 digest와 pre-W2 incomplete-v1 digest를 golden으로 고정했다. Raw JSON의
공백/객체 field 순서는 decode 뒤 같은 DTO/hash가 되지만 DTO serialization/framing 자체는
hash ABI다. Production `LegacyOnly` checkpoint writer는 모든 capture category의 attachment를
계속 suppress/non-replay-safe 처리하면서 서로 다른 state hash와 checkpoint ID는 보존한다.
Capability-free legacy hash와 기존 complete-v1 golden, epoch 5는 바뀌지 않았다.

TDD는 missing projection compile RED와 dimension bytes가 빠진 pre-frame hash collision
RED에서 시작했다. Focused projection/round-trip/unwind/W0-W2 contract/hash/checkpoint-lane
회귀가 green이고, full `tex-vm`은 681개 lib와 모든 integration target, full
`tex-checkpoint`는 68개 lib와 모든 compatibility/golden target을 통과했다. Canonical
workspace Clippy도 green이다. Exact carrier/symbol audit에는 의도한 projection/capture,
document write/restore, hash path만 있으며 source/builtin/`Primitive`/scanner/arithmetic/
recovery/query/renderer caller는 없다. 다음 단위 W3는 parameter-local scanner,
arithmetic/recovery/query, source activation과 epoch 6을 atomic하게 수행한다.

W2 Pro remediation 전 clean full workspace는 239개 latexd lib, 5931.38초의 758/758
compiler integration, 679/679 VM lib와 나머지 모든 target이 green이었다. Remediation
후에는 `latexd`를 제외한 workspace 전체, 239개 latexd lib, 681개 VM lib와 모든 VM
integration, 68개 checkpoint lib와 모든 checkpoint target, canonical Clippy가 green이다.
Full workspace 병렬 smoke 재실행 두 번은 W2와 무관한 기존 케이스에서 각각 한 번씩
실패했지만 exact isolated rerun은 같은 binary/target에서 모두 통과했다. 이 cross-test
flake는 `RISK_REGISTER.md`의 `TEST-005`로 추적하며 W2 성공으로 숨기지 않는다. 기존 대형
arXiv corpus test는 계속 manual/nightly용으로 명시적으로 ignored다.

W2 Pro review `6a88490b-7640-83e8-aa45-8d9c50fc000c`는 confidence 0.94로
`REVISE`했다. 지적된 public `VmRestoreError` source compatibility는 deprecated
`UnsupportedDimensionParameterState` symbol과 기존 display를 보존하되 성공하는 state
restore에서는 더 이상 emit하지 않는 회귀로 닫았다. Restore priority는 valid state/no
command 성공, invalid state/no command invalid-state, valid state/command typed
unsupported-command, invalid state/command invalid-state의 네 칸으로 고정했다. 모든 layered
state validation은 fresh VM/interner mutation 전에 끝나고 이후 typed assignment는
infallible하므로 late-invalid deepest layer도 caller interner를 바꾸지 않는다.

같은 group의 반복 local assignment 뒤 nested global nondefault assignment가 모든 pending
restore를 취소해 정확히 root owner와 빈 local layers만 남기는 projection/restore/unwind
회귀를 추가했다. Generic checkpoint 소비자는 metadata attachment flag, 정확히 하나의
restorable attachment, continuation safety, complete VM hash, checkpoint ID, 실제 restore를
모두 만족해야 replay-safe다. Dimension attachment에 stale metadata를 주입한 회귀는 hash나
ID 한쪽만 바꿔서는 계속 거부되고 v2 hash와 ID를 함께 rekey한 뒤에만 허용되며, 이후 state
mutation은 다시 거부됨을 고정한다.

Remediation closure Pro packet은 준비했지만 2026-08-21 두 번의 제출 시도 모두 shared
browser broker가 Playwright `Browser.close: Connection closed while reading from the driver`
로 startup 중 종료되어 새 verdict를 받지 못했다. 이는 코드 review rejection이 아니며,
기존 `REVISE` findings, remediation evidence와 검증 결과를 이 문서와 보존된 local review
packet에서 추적한다.

W3 readiness 재검토 `6a8862e6-12a4-83e8-94ab-2cd2088661bd`는 confidence 0.96의
`REVISE_PLAN`을 반환했다. 기존 15-case native activation matrix가 요구하는 `em`/`ex`에는
durable current-font identity와 exact quad/x-height metric context가 필요하고, `true*` unit에는
operational `\mag` owner가 필요하지만 현재 VM에는 둘 다 없다. 이를 W3 scanner 안에서
hard-code하거나 pt/sp-only로 축소하면 authoritative oracle, passive command identity와 epoch-6
atomicity가 서로 다른 실행 의미를 가리킨다. 따라서 W3는 source activation을 시작할 수 없고,
current-font/metric과 magnification의 owner, persistence, capability, semantic identity와 epoch
배치를 별도 review가 결정할 때까지 blocked다.

승인된 non-production 선행 단위 W2.5-SC0는 `ae0858e`에서 완료했다. 새
`scripts/check_dimension_scan_context_oracle.py`는 fresh INITEX `nullfont`, cmr10과 distinct
cmr7, group restore, repeated/scaled/at/alias/dynamic font selection, missing TFM과 invalid at-size,
font/`\mag` interaction의 10개 case와 `\mag` default/direct/sign/scope/globaldefs/alias/dynamic/
afterassignment/true-unit/reassignment/error-recovery의 12개 case를 각각 독립 `pdftex -ini`
process에서 실행한다. Versioned fixture는 exact observation/diagnostic/exit/source hash를
동결하고 CI artifact는 engine path/version/SHA-256, locale/timezone, `kpsewhich`/TEXMF,
cmr10.tfm과 cmr7.tfm의 resolved path/SHA-256, exact source/raw output과 process count를 보존한다.
두 final run의 report bytes는 같고 기존 30-process hangindent oracle도 변하지 않았다.

W2.5 contract는 미래 scanner가 file lookup이나 fallback을 직접 수행하지 않고 논리적
`DimensionScanContext`에서 magnification, stable current-font identity, `quad_sp`,
`x_height_sp`, metric provenance를 읽는 consumer여야 함을 고정했다. Production owner type은
의도적으로 선택하지 않았고 unavailable context는 typed no-fallback이어야 한다. Source-visible
font/`\mag`를 epoch 5에 추가하지 않으며, state/command capability, snapshot/hash/writer와
generic `\dimen` behavior도 바꾸지 않았다. Readiness target 5/5, full tex-vm 681 lib와 모든
integration, full tex-checkpoint 68 lib와 모든 target, standalone latexd lib 239/239, 기존
hangindent policy/oracle 9/9, canonical Clippy와 fmt/diff check가 green이다. Stale W0 policy
guard가 dormant W1/W2 owner를 잘못 거부하던 문제는 source primitive/builtin 금지를 보존한
별도 test-only `e81ff8c`로 먼저 수정했다.

Post-SC0 architecture Pro review `6a886eee-a3ac-83ee-bae5-603ff0aa2ea0`는
confidence 0.93의 `PROCEED_EXACT_TFM`을 반환했다. 이에 owner-neutral prerequisite인
`tex-tfm-metrics`를 `927b0dd`로 추가했다. 이 crate는 caller가 제공한 raw TFM bytes에서
design size, `fontdimen5` x-height, `fontdimen6` quad와 TFM-only SHA-256 identity를 읽고,
TeX82 `store_scaled`의 nested integer arithmetic로 effective size의 signed scaled-point
값을 계산한다. Filesystem/resolver, Type1, renderer, VM, current-font, snapshot/capability/
epoch와 floating point 의존성은 없다.

TDD는 absent API compile RED, SHA-256 golden RED, 큰 홀수 size에서 naive multiply가 native
결과보다 1sp 큰 `8388633`을 내는 RED 순서로 진행했다. 마지막 케이스는 TeX82 알고리즘으로
수정한 뒤 pdfTeX의 cmr10-at-8388609sp quad `8388632sp`와 일치한다. cmr10 natural/12pt와
cmr7 natural quad/x-height golden, signed fix-word, malformed TFM, nonpositive/overflow size도
고정했다. 새 crate 5/5, 기존 tex-fonts 11/11, full tex-vm 681 lib와 모든 integration,
full tex-checkpoint 68 lib와 모든 target, latexd lib 239/239, package/canonical workspace
Clippy와 fmt/diff check가 green이다. Frozen IntegerParameter V1, command/capability, epoch 5와
production behavior에는 diff가 없다.

후속 TeX82 source/self-review는 `np<7`인 유효 TFM이 빠진 fontdimen을 0으로 채운다는 점을
찾았다. 기존 구현은 `np=5`에서 quad 부재를 malformed로 거부했으므로, native 계약으로
테스트를 먼저 RED로 바꾼 뒤 `987cde0`에서 `np=5`의 quad=0/x-height 유지와 `np=4`의
quad=x-height=0을 구현했다. 두 synthetic TFM은 fresh pdfTeX INITEX에서도 각각 같은 값을
출력했고, crate 6/6 및 package/canonical Clippy가 다시 green이다. 이는 missing TFM file의
no-fallback 정책과 별개다.

이어지는 non-production TFM validity gate는 새
`scripts/check_tfm_validity_oracle.py`와 versioned fixture로 cmr10/cmex10의 original 15개 exact byte
mutation을 각각 fresh pdfTeX INITEX process에서 실행한다. Native는 cmr10 control,
`np=5/4/0`, declared length 뒤 trailing word를 받아들이고, zero width-table count,
character width index/cycle, width[0]/fix-word, unselected `fontdimen2`, selected
`fontdimen5`, lig/kern, kern fix-word, extensible recipe 손상을 `Bad metric (TFM) file`로
거부한다. 모든 case는 exact mutated-TFM/source SHA-256, diagnostic, observation, exit와
sentinel을 고정하고 CI report는 engine/base-TFM/raw-output/environment/process provenance를
보존한다. 두 final report는 SHA-256
`5db4edc5db6269806a8e9171f1c4d549eedc2f15c076db613a2d31eb472a965a`로 byte-identical이고,
새 policy/oracle 7/7과 전체 repository policy 76/76이 green이다.

이 matrix는 당시 API가 exact DP1 dimension-subset parser이지 full TFM validity validator가
아님을 명시했다. Unrelated invalid table을 일부 받아들이고 native가 허용하는 trailing word를
strict length mismatch로 거부하므로 source-visible font load success로 사용할 수 없다. 이어진
implementation review가 narrow API와 complete TeX82 validator 중 선행 단위를 고르도록 했고,
그 판정 전까지 `ARCH-016`과 W3를 blocked로 유지했다. 이 evidence unit은 production crate,
VM dependency, capability, snapshot, hash, writer, epoch를 바꾸지 않았다.

MAG1 closure 뒤 `ARCH-016` Phase 1은 official `tex.web` full source SHA-256
`c62ab513ef167e93f71a23bd34f311e243210afd7c7a0f9b779614b71e398324`와
`read_font_info` loader-section SHA-256
`57f665ae4cc87c721d444fdde0a1817f194f44bab18388c42a1d26d830c6ddc8`를 oracle report에
고정하고 matrix를 25 fresh INITEX process로 확장했다. Size halfword high bit, invalid bc/ec,
aggregate length mismatch, zero width/height/depth/italic counts, short header, sub-1pt design
size와 premature EOF는 exact bad-TFM diagnostic/nullfont/sentinel로 거부된다. 반대로 slant는
scaled dimension과 다른 signed pure-number path라 sign byte 1도 받아들인다. 두 report는
SHA-256 `59d521eefac1ffa7e0068262c51ae5d764667015111762ad0b8bd559a5848818`로
byte-identical이다. 이는 source preamble/header/EOF inventory만 닫으며, character/tag,
zero-entry, lig/kern, extensible branch expansion과 complete opaque validator는 계속 open이다.

Phase 2는 matrix를 37 process로 늘려 character info의 height/depth/italic index, ligature/
extensible tag index, out-of-range charlist target과 height/depth/italic fix-word sign 및
entry-zero nonzero 조건을 각각 분리했다. 12개 mutation 모두 native exact bad-TFM recovery로
거부되고, 두 report SHA-256은
`9d5d7174cbd4d30e6bcf67a2dd7a79a51dfe0e950e79c1bfb91fa50538d3643e`로
일치한다. 이 단계로 character-info와 box-dimension symmetry inventory는 닫혔다. 남은 oracle
범위는 lig/kern instruction 및 extensible recipe의 개별 branch이고, validator production API는
여전히 시작하지 않는다.

Phase 3는 matrix를 44 process로 늘려 lig/kern next character, ligature target, kern index,
forward skip과 extensible top/middle/bottom character를 독립 mutation으로 고정했다. 기존
restart index, kern fix-word와 required repeat witness를 합쳐 pinned `read_font_info`의 모든
targeted natural-size rejection branch corpus가 닫혔다. 이는 complete at-size compatibility
주장이 아니다. 두 final report는 SHA-256
`faa274a7b1f65bad3cc52f1ec94fe680530fc341eedc79c39e538ef93294976b`로 byte-identical이다.
이 evidence는 production API를 추가하지 않으며, immutable bytes와 complete validation을 묶는
opaque validator의 별도 Pro review와 TDD 구현 전까지 source-visible loader와 W3는 계속 blocked다.

후속 validator readiness Pro review `6a8ddef5-7b84-83e9-a8ff-b24a2c752739`는 confidence
0.96의 `REVISE_TFM_PLAN`을 반환했다. 44개 matrix는 targeted natural-size rejection corpus이지
complete at-size compatibility가 아니다. 동일한 nonzero table-zero fix word가 1sp에서는 0으로
scale되어 native load되고 16sp에서는 nonzero가 되어 bad TFM으로 거부되는 반례가 raw-only
validation을 기각했다. 따라서 지금 허용된 범위는 case-specific size schema, source-rule ledger,
positive/EOF/state closure뿐이며 Rust `font_load` module이나 public proof type은 금지한다.

Phase 4는 matrix를 82 process로 늘리고 모든 case에 natural/explicit-at size를 고정했다.
cmr10 1sp/16sp 및 최대 legal size control, invalid 0/limit recovery, width/height/depth/italic
zero-entry의 동일-byte 1sp accept/16sp reject pair를 native fixture에 넣었다. Empty range 두 형태와
ec256 rejection, 1/2/3/8193-byte trailing suffix, minimal header, exact-1pt design size, 유효/무효
8번째 parameter도 고정했다. Stateful closure는 valid restart/boundary character/boundary label,
2/3-node charlist cycle, range 안의 absent charlist acceptance와 ligature/extensible character-existence
rejection을 분리한다. 두 final report SHA-256은
`bb48c1a684727289ff254c394faa5285595b3f5aed7663e28d0b717c45d7a4aa`로 byte-identical이다.

Official source predicate, dependency, native witness, future private phase와 coarse public error를
`docs/tex82-read-font-info-validation-rules.md` source-rule ledger에 연결했다. 이 82-case matrix는
targeted finite compatibility corpus이지 exhaustive proof가 아니다. Generated property,
structure-aware differential, fuzz/no-panic, private whole-oracle parity와 substitution gate는 후속
구현/publication gate로 남는다. Phase 4 fixture/ledger readiness Pro review 전에는 private Rust
validator를 시작하지 않고, public proof type은 모든 private gate와 별도 review 전까지 금지한다.

Phase 4 closure Pro review `6a8e2bef-e164-83e8-99ee-be8002ced80f`는 confidence 0.89의
`PROCEED_PRIVATE_TFM_VALIDATOR`를 반환했다. 승인 범위는 root-private
effective-size/preamble/range/layout/frame/header phase 하나뿐이다. `962094c`는 외부에서 import할 수
없는 `HeaderCheckedTfm`을 추가해 동일 `Arc<[u8]>`, bound size, raw counts와 normalized character
domain, 전체 checked table ranges, declared endpoint, 서로 다른 raw/frame digest type 및 raw/projected
design size를 보존한다. Public dimension-subset API는 호출하거나 변경하지 않고 character/box/
lig-kern/extensible/parameter contents와 DP1 dimension은 아직 읽지 않는다.

Strict RED는 private module/API 부재를 각각 확인했고, GREEN은 private unit 34개로 12 count high-bit,
256 valid empty range, 모든 first-phase truncation, generated suffix invariance와 digest role,
header/design boundary, pointer-identical ownership, size binding, later-invalid separation 및 bounded
arbitrary-input no-panic을 통과한다. 기존 exact-metric 6, subset-boundary 5, doctest 3, package/canonical
Clippy, focused Python policy 8 및 82-process native hash
`bb48c1a684727289ff254c394faa5285595b3f5aed7663e28d0b717c45d7a4aa`도 유지된다. 다음
character/charlist phase 전에는 이 private implementation review가 필요하다.
Private implementation review `6a8e358c-697c-83e8-a6ba-881a469553d7`는 confidence 0.94의
`REVISE_PRIVATE_TFM_HEADER`를 반환했다. Rust header predicate 자체의 defect는 찾지 않았지만, 첫
machine ledger가 predicate/dependency/witness를 다른 rule id로 옮겨도 green일 수 있음을 지적했다.
수정된 `scripts/check_tfm_validation_ledger.py`는 canonical JSON contract와 대조한다.
33/33 semantic rule cells, source ordinal, unique source anchor, symbolic dependency, exact witness list,
proof ownership을 검증한다. Source-late EOF 두 규칙이 이미 `HeaderCheckedTfm`에 속한다는 점도 source
order와 분리해 고정하며, policy test가 cell swap과 proof-owner 이동을 fail-closed한다.

이어 content-addressed v2 corpus는 83 case bytes를 70 unique SHA-256 blobs로 중복 제거해 고정했다.
각 case는 requested/resolved size, 별도 `validator_input_size_sp`,
`AcceptedByNativeLoader`/`MalformedTfm`/`InvalidEffectiveSize`, first rejecting rule과 supports-rules를
기록한다. Native oracle은 mutation을 재실행하지 않고 blob을 직접 사용하며 Rust private header test도
same persisted bytes와 digest를 읽어 정확한 proof ownership에 따라 83개를 분류한다. Python policy는
manifest keyset, mutation equivalence와 missing/corrupt/orphan blob을 검증한다. Supplemental native
upper-positive case는 design fix word `0x7fffffff`, resolved `2^27-1`sp, quad `134218095sp`, x-height
`57788153sp`를 양성으로 고정한다. Rust는 exact `lf=32767` maximum frame을 accept하고 1-byte-short frame을
reject하며 128개 structurally consistent generated preamble의 exact layout도 확인한다. 이 remediation의
header-closure Pro review `6a8e45fc-4bd0-83ee-b4f8-e2c948311ae1`는 confidence 0.91의
`PROCEED_PRIVATE_TFM_CHARACTER`를 반환했다. 따라서 다음 단위는 `HeaderCheckedTfm`을 값으로 소비하고
그 predecessor를 그대로 보존하는 root-private `CharacterCheckedTfm` 하나로 제한한다. Character record의
width/height/depth/italic bounds, ligature/extensible tag index bounds, range-only charlist target과 source-order
bounded cycle만 검증하며 width-zero record도 모든 검사를 통과해야 한다. Header exact private variant,
reviewed v1 contract digest와 정확한 4개 character proof owner를 먼저 고정한다. Box scaling, entry-zero,
lig/kern instruction, extensible recipe, parameter, public validator/caller, owner, resolver, source loader와 W3는
계속 blocked이고 character closure 뒤 새 Pro review 전에는 시작하지 않는다.

현재 private `CharacterCheckedTfm` implementation은 predecessor를 field 복사 없이 값으로 소유하고,
character-code 순서로 width/height/depth/italic 및 ligature/extensible index를 검사한 다음 range-only
charlist와 bounded source-order cycle 검사를 수행한다. Width-zero record도 생략하지 않으며 existence
bitset은 모든 record 검사 뒤에만 유도한다. Persisted v2 corpus는 83/83 phase outcome과
10/10 exact character-owned rejections를 고정하고, exhaustive small-graph domains `1..=5`, full 256-code
chain/cycle, 512 generated arbitrary-record no-panic, compound precedence, later-table isolation, suffix/frame
identity와 zero public/production reachability를 검증한다. Character closure review 전까지
box scaling remains blocked.

Character-closure Pro review `6a939670-0fc8-83e8-923f-ebaed26b4c72`는 confidence 0.94의
`PROCEED_PRIVATE_TFM_BOX`를 반환했다. 다음 구현 단위는 exact predecessor를 값으로 소비하고 보존하며
bound effective size로 width/height/depth/italic 네 table 전체를 TeX82 `store_scaled`와 동일하게
scale한 뒤 scaled entry zero 네 개를 source order로 검사하는 private `BoxCheckedTfm` implementation
하나뿐이다. Box closure 전에는 adjacent character field precedence, reachable input에서
`CharListTraversalLimit` 불가도달, AST 기반 visibility/reference 정책, reviewed manifest/native-report
직접 결속을 먼저 fail-closed한다. Kern scaling을 포함한 lig/kern remains blocked이고 extensible,
parameter, public/crate-visible API, production caller, font owner/resolver/cache, source loading, W3도
다음 box-closure Pro review 전까지 금지한다.

Character closure hardening은 four adjacent metric precedence pairs를 exact private
variant로 고정했고 exhaustive domains `1..=5`와 512 generated inputs에서
`CharListTraversalLimit` remains unreachable를 직접 검사한다. `syn` AST gate와
AST negative mutants는 function-pointer alias, wrapper, re-export, macro reference,
alternate item/field/associated/foreign visibility를 fail-closed한다. Rust phase bridge는 reviewed v2
manifest `db680c23a099b5b39c484d34c357116fc8d6967a9151db4108af0ddf4cfbb0be`와
canonical native fixture `9df44bf4b157acfb65fa0d5cc7de4d42ba7f869bae460e07daf984e1fbca19b4`를
직접 결속하고, Python canonical-object pin은 case id, size, classification, first rule,
blob mapping mutation을 거부한다. Ledger policy, native oracle, Rust suite는 one required
CI job 안에서 source order로 실행된다. 이 세 gate는 one required CI job에 속한다.

승인된 private `BoxCheckedTfm` 구현은 이제 `CharacterCheckedTfm`을 값으로
소비·보존하고 bound effective size만으로 width/height/depth/italic 전체를 literal
TeX82 `store_scaled` 순서로 변환한다. 모든 word를 먼저 scale한 다음 네 entry-zero를
source order로 검사한다. Exact private tests는 모든 1..=254 sign byte와 table/index
precedence, 1sp/16sp entry-zero 반례, predecessor identity, suffix/later-table isolation,
maximum geometry, generated sign-valid inputs, 그리고 persisted corpus 83/83 phase
outcome을 고정한다. AST gate는 `Clone` proof-state mutant도 거부하고 machine ledger는
세 규칙의 exact `BoxCheckedTfm` proof ownership을 별도로 고정한다.

Source pin과 네이티브 exact-sp 증거는
`docs/tex82-read-font-info-box-scaling.md` 및
`tfm-box-scaling-oracle-v1.json`에 있다. Fresh pdfTeX INITEX matrix는
21 effective sizes × 10 fix words를 21 process로 측정하고, width/italic의 signed result와 box에서
negative height/depth가 0으로 관찰되는 차이를 함께 고정한다. Native oracle은 required
CI job에서 Rust suite 전에 실행되고 report를 업로드한다. 이 구현은 다음 Pro box
closure review 전까지 root-private이고 production caller가 없다. Kern scaling을 포함한
lig/kern remains blocked이며 extensible, parameter, public owner/API, source loading과 W3도
계속 blocked다.

Box-closure Pro review `6a93a948-81a8-83ee-8173-a0a58dbe1a08`은 confidence 0.95의
`PROCEED_PRIVATE_TFM_LIGKERN`을 반환했다. 리뷰는 box 구현과 증거에서 blocking
결함을 찾지 않았고, 다음 단위를 `BoxCheckedTfm`에서 `LigKernCheckedTfm`으로 가는
instruction/boundary validation 하나로 제한했다. Native oracle은 덮어쓰기 전 입력의
base TFM SHA-256까지 직접 확인하고, AST policy는 각 proof state마다
exactly one production construction과 exactly one authorized return path를 요구한다. 이 보강은
테스트로 고정했다.
Kern fix-word scaling은 이번 단위에 포함하지 않으며, lig/kern closure Pro review 뒤에만
`LigKernCheckedTfm`을 소비하는 별도 `KernCheckedTfm` successor로 진행한다. Reviewed v1
machine contract에서 `TFM-KERN-001`이 lig/kern owner에 묶인 부분은 v1을 변경하지 않고
명시적인 다음 contract version에서 분리한다.

그 전환은 `tfm-validation-rule-transition-v2.json`으로 고정됐다. Reviewed v1의
canonical digest를 predecessor로 묶고, `check_existence`와 lig/kern instruction
source pin 중 후자는
`a105c3b6349d6ad4c15e37f3cc0d8b64670c14ffc3f79cdd827da05043d28c5d`다.
정확한 source order와 구현 경계는 `docs/tex82-read-font-info-lig-kern.md`를
따른다.

승인된 private `LigKernCheckedTfm` implementation은 이제 `BoxCheckedTfm`을
값으로 소비·보존하고, 모든 instruction을 source order로 decode하면서 restart,
first boundary character, ordinary next/ligature/kern-index/forward-skip, final
boundary label을 검사한다. 83/83 persisted corpus phase outcomes와
8/8 exact lig/kern-owned rejections을 고정했고, 독립 oracle의 4,096 generated programs와
32,755-instruction absolute maximum도 통과한다. AST gate는 이 상태에도 exactly one
production construction과 authorized return path만 허용한다. 이 단계에서
kern words remain unread and unscaled이며, kern scaling은 전용 closure review
전까지 계속 blocked다.

Lig/kern closure Pro review `6a93b53b-e6b0-83ee-92f5-686badb00774`는 confidence
0.94의 `REVISE_PRIVATE_TFM_LIGKERN`을 반환했다. 알고리즘 결함은 없었지만 잘못된
최대치, unsafe `ptr::read` 복제 우회, rule-to-runtime 투영 부재를 blocking evidence
defect로 판정했다. 보강은 empty-domain 32,755-instruction absolute maximum과 restart,
forward, kern의 count-1/count 경계, module-level unsafe 금지 및 exact mutant, 그리고 v2
`source_predicate_projections`의 8-rule total/unique coverage로 고정한다. 새 closure
review 전에는 `KernCheckedTfm`을 시작하지 않는다.

Replacement closure review `6a93bc49-6f74-83ee-b517-7f02fcebb9f9`는
confidence 0.93의 `PROCEED_PRIVATE_TFM_KERN`을 반환했다. 그 승인 범위는 exact
`LigKernCheckedTfm`을 값으로 소비하는 root-private `KernCheckedTfm` 하나뿐이다.
새 immutable `tfm-kern-source-contract-v1.json`은 fix-word 계산 lines 11108..11130
(`306907b8734bfa4dc990546e1fb84d0158c2b9af2338faed18808a06c4bfa58e`),
size normalization lines 11142..11148
(`e4db0f873ddda4dc750831a8ddcb436bb44dae7cb41044314837a1895a9c1906`), kern
loop lines 11173..11174
(`d1b13b62579f82c3fec9ea7fbf275c751ea1e7eb31a02c2d703233c7c84760f1`)를
pin한다. 다음 구현은 참조 여부와 무관하게 whole `nk` table을 source order로
scale하고 no entry-zero check 경계를 보존한다. `include!`/attribute-macro construction
우회와 `nk=32755`는 RED policy/test로 먼저 고정하며, dedicated kern closure review
전에는 extensible/parameter/completion/public/production 단계를 시작하지 않는다.

Strict TDD로 추가된 private `KernCheckedTfm` implementation은 exact lig/kern
predecessor를 값으로 보존하고 whole kern range만 읽어 scale한다. Focused evidence는
254 forbidden signs, 21 effective sizes × 10 fix words, first-invalid source order,
32,755-word absolute kern maximum, all `TailCheckedTfm` witnesses의 pass-through,
same raw allocation, later-table/suffix isolation과 no entry-zero check를 고정한다.
AST policy는 production `include!`와 unapproved proof-state attributes를 거부한다.
RED source digest와 실제 진단은 `docs/evidence/tex-tfm-kern-tdd-red-v1.md`에
`fa3cbfd93cd19b47182be11b1bfa382b8fe4da29f373c55461c3a25d348b5074` 및
`b894741a032c1438cc18462d9e9b38e9a3739aa01649d85c05e193f2e252e947`로 남겼다.
이 구현은 root-private/no-caller 상태이며 dedicated kern closure review 전에는
다음 validator state를 시작하지 않는다.

Kern closure Pro review `6a93c613-4678-83e9-abc3-1ce9d58da7d7`는 confidence
0.95의 `PROCEED_PRIVATE_TFM_EXTENSIBLE`을 반환했다. 현재 kern 산술, whole-table
source order, `nk=32755`, predecessor provenance, later-table isolation 및
construction policy에는 blocking defect가 없다. 다음 승인은 exact
`KernCheckedTfm`을 값으로 소비하는 root-private `ExtensibleCheckedTfm` 하나로
제한된다. 구현 전에 immutable v3 ownership transition으로 `TFM-EXT-001..002`만
현재 effective `TailCheckedTfm` owner에서 옮기고, ledger를 ordered cumulative
v2→v3 chain으로 일반화하며, optional zero와 mandatory repeat를 포함한 focused
source contract를 pin한다. Parameter 세 규칙과 completion/public/caller/loading/W3는
계속 blocked이고, extensible closure Pro review 전에는 시작하지 않는다. 정확한
판정과 artifact digest는 `docs/evidence/tex-tfm-kern-pro-closure-v1.md`에 기록한다.

Extensible 준비의 첫 작업 단위로 immutable
`tfm-validation-rule-transition-v3.json`을 추가했다. Raw SHA-256은
`5929817fa92f3f8ead2a05ba33476281bb16ab5661eef5926730fe6fa27ce09d`,
canonical SHA-256은
`3206379d5f6f6748c2d532da83df565a187aee2077e936a67672336d10569ccf`다.
이 transition은 reviewed v2 raw/canonical identity를 predecessor로 pin하고
`ExtensibleCheckedTfm`만 추가하며 `TFM-EXT-001..002`만 현재 effective tail
owner에서 옮긴다. Ledger는 이제 ordered v2→v3 chain의 omission/reorder,
wrong current owner, duplicate move, repeated earlier move와 predecessor drift를
fail-closed하고 active ownership을 LigKern 8, Kern 1, Extensible 2, Tail 3으로
계산한다. Focused extensible source contract와 RED 전에는 production type/function을
추가하지 않는다.

Immutable `tfm-extensible-source-contract-v1.json`은 ownership v3와 kern input
contract를 raw/canonical identity로 함께 pin한다. Contract 자체 raw SHA-256은
`5ce088a9e04d5de598fbabd4d59347f0e7c089f7cb491ebffe83314d3fc9ebdd`,
canonical SHA-256은
`e64c6d3d5afbf0349cab44eb22e57d0dc799786dbeddbc6c09c33e0f07dcb125`다.
Official source의 existence helper lines 11150..11154
(`50b7893997fe98c90314983b83456c0fa15f577d02e91e2a03cf2a8034765c63`)와
complete recipe loop lines 11176..11183
(`c155058da84f06e687bd1cf226e3fc9900280abb1e4e60783360cb31f8f0c7cc`)를
고정한다. `a/b/c` zero는 absent optional이고 `d` repeat zero도 실제 character
existence를 요구한다. Whole `ne` iteration과 no parameter/suffix read를 보존하며,
successful absolute maximum은 existing character와 nonzero width index를 위한
14-word overhead 때문에 `ne=32753`이다. 상세 경계는
`docs/tex82-read-font-info-extensibles.md`를 따른다.

Strict TDD로 private `ExtensibleCheckedTfm`과 typed recipe/error를 추가했다.
`check_extensibles`는 exact `KernCheckedTfm`을 값으로 소비하고 predecessor-bound
whole recipe range만 top/middle/bottom/repeat source order로 검사한다. Optional
zero bypass, mandatory repeat zero, first recipe/field, unreferenced invalid recipe,
successful `ne=32753`와 declared `ne=32755` first-repeat rejection, parameter/suffix
isolation, same raw allocation, 8/8 extensible-owned native rejections 및 모든
parameter-owned pass-through를 고정했다. AST registry는 exactly one construction과
zero caller를 허용한다. RED record는
`docs/evidence/tex-tfm-extensible-tdd-red-v1.md`이며 pre-test source/policy digest는
`3883c90f95865262df95f4073f705189f52316e354a1b5fcde51f39948076a60`과
`325902c3d9e130ccf277ef252ac64275c6a871969c808d384dd72029b2d146f2`다.
Parameter/completion/public/production work는 dedicated extensible closure Pro review
전까지 계속 blocked다.

Extensible closure Pro review `6a93d6b7-9f68-83e8-a8c1-86073852b953`는
confidence 0.90의 `REVISE_PRIVATE_TFM_EXTENSIBLE`을 반환했다. Rust recipe loop,
exact geometry, predecessor/provenance, parameter/suffix isolation, typed storage,
v2→v3 ownership content와 zero-caller policy에는 defect가 없었다. Blocking finding은
malformed valid-JSON shape가 ledger checker의 iteration, `Counter`, `set`, dictionary
또는 membership 연산에서 exception을 낼 수 있다는 점 하나다. Prospective RED는
nested shape 20개 exception과 top-level consumer 8개 exception을 재현했다. Checker는
이제 contract/transition/chain container와 projection/rule/dependency/witness/owner의
string shape를 연산 전에 검증하고 controlled policy error를 반환한다. TFM Python
65 tests와 33-rule/83-witness standalone v2→v3 ledger는 동일 owner count로 GREEN이다.
Rust 및 immutable artifact는 변경하지 않았다. 정확한 evidence는
`docs/evidence/tex-tfm-extensible-pro-remediation-v1.md`에 기록하며, narrow renewed
closure review가 승인하기 전에는 parameter transition/contract/RED를 시작하지 않는다.

Renewed closure review `6a93dda5-4d88-83e8-b9a9-55cc15d33187`는 confidence
0.95의 `PROCEED_PRIVATE_TFM_PARAMETER`를 반환했다. Reviewed valid-JSON matrix의
traceback blocker는 닫혔고 Rust extensible/AST/v1/v2/v3/source contract와 owner
count에는 추가 변경이 필요 없다. 다음 작업은 v3를 raw/canonical identity로 pin하고
`TFM-PARAM-001..003`만 effective `TailCheckedTfm`에서 새
`ParameterCheckedTfm`으로 옮기는 immutable transition, exact parameter source
contract, prospective RED, 그리고 root-private/no-caller by-value parameter phase
하나로 제한한다. 새 schema scalar는 bool/int equality를 허용하지 않는 type-strict
검사를 사용하고 대표 malformed shape는 category diagnostic도 assert한다. Completion,
visibility, caller, loading, cache, serialization, persistence, VM, checkpoint와 W3는
dedicated parameter closure review까지 blocked다. 정확한 review identity는
`docs/evidence/tex-tfm-extensible-pro-closure-v1.md`에 기록한다.

Parameter 준비의 첫 작업 단위로 immutable
`tfm-validation-rule-transition-v4.json`을 추가했다. Raw SHA-256은
`edbccde695940a26634735f79bad60d64f8a11c63f8d48c927cfad194b4cd88e`,
canonical SHA-256은
`245cdd552002ef8f4395cf8f8dcf2412f7a883256324cd71c3c0ac138ce5f536`다.
이 transition은 reviewed v3 raw/canonical identity를 predecessor로 pin하고
`ParameterCheckedTfm`만 추가하며 `TFM-PARAM-001..003`만 현재 effective tail
owner에서 옮긴다. Ledger는 ordered v2→v3→v4 chain과 type-strict v4 schema
scalar를 fail-closed하고 active ownership을 LigKern 8, Kern 1, Extensible 2,
Parameter 3, Tail 0으로 계산한다. Exact parameter source contract와 prospective
RED 전에는 parameter production type/function을 추가하지 않는다.

Focused `tfm-parameter-source-contract-v1.json`도 immutable하게 고정했다. Raw
SHA-256은 `223aad57857393d02096adbdaa9cc587be13c515e9e7e86e1b19454f0c8164dd`,
canonical SHA-256은
`90983c5403e96dacbf16767a5cb343ca91c7913d7e60925a497b38870ab36265`다.
Official parameter context lines 11188..11199와 slant/non-slant/EOF/zero-fill
subrange를 각각 pin한다. Slant는 signed 12.20에서 16.16으로 네 low bit를
버리며 size scaling을 하지 않고, parameter 2..`np`는 `store_scaled`를 사용한다.
Whole declared loop 뒤 missing standard slot만 7까지 zero-fill하며 exact geometry
maximum은 `np=32755`다. EOF line은 source ordering context로 pin하지만 이 phase의
read/ownership에서는 제외한다. 상세는 `docs/tex82-read-font-info-parameters.md`를
따르며 production은 prospective RED 뒤에만 시작한다.

Strict TDD로 private `ParameterCheckedTfm` implementation을 추가했다. 새
`SignedSlant`는 size와 독립적인 signed 16.16 값을 저장하고, parameter 2 이후는
21 effective sizes × 10 fix words의 native matrix와 같은 exact `store_scaled`
결과를 보존한다. 254 forbidden sign 각각, source-order
parameter 2/5/8 failure, `np=0` zero-fill, `np>7` retained extras, successful
`np=32755`와 마지막 word rejection, suffix isolation, same raw allocation,
8/8 parameter witnesses를 검증한다. AST policy는 단 하나의 private constructor와
zero caller를 허용한다. RED identity는
`docs/evidence/tex-tfm-parameter-tdd-red-v1.md`에 기록했다. Completion/public/
caller/loading/cache/serialization/persistence/VM/checkpoint/W3는 dedicated
parameter closure review까지 blocked다.

Parameter closure Pro review `6a93e9d1-5100-83ee-85a3-cb84f168bbf9`는
confidence 0.88의 `PROCEED_PRIVATE_TFM_COMPLETION`을 반환했다. Signed slant,
whole-`np` scaling/source order, zero fill, retained extras, `np=32755`,
EOF/suffix exclusion과 predecessor provenance에는 blocker가 없다. 현재 AST
policy가 future out-of-line child module의 descendant construction/call을 보지
못할 수 있다는 residual issue는 zero caller인 현재 baseline에는 비차단이지만
다음 structural hardening에서 mutant로 닫는다. 승인 범위는 test-only
whole-oracle/no-panic/completion-hardening design까지이며 기존 parameter 코드,
immutable artifact와 zero-caller 상태를 동결한다. Production caller, complete
state construction, visibility 및 모든 integration은 별도 review 전까지 계속
blocked다. 정확한 identity와 제한은
`docs/evidence/tex-tfm-parameter-pro-closure-v1.md`에 기록한다.

Focused strict-TDD hardening now closes that residual structural gap:
out-of-line module mutants are now rejected for both `mod bypass;` and
`#[path = "bypass.rs"] mod bypass;`; production code remains zero caller.

Generated test-only hardening is also GREEN: the `np=0..8` slot matrix,
32,768 slant low-nibble cases, 512 sign-valid independent-scaler cases, and
256 invalid-sign first-failure cases run the whole private chain under
`catch_unwind`. Arithmetic/indexing no-panic explicitly excludes allocator exhaustion,
and production code remains zero caller. Final test-bearing source
SHA-256 is `33da91f8a9dd058ec1839a8ef65f0b3e7acc915625866ed5d7b17d18b8e2a717`;
prospective RED is in
`docs/evidence/tex-tfm-parameter-hardening-tdd-red-v1.md`.

`docs/tex82-read-font-info-completion-hardening.md` is design only for a future
zero-rule completion marker. It keeps all 33 v4 rules at their current owners,
excludes TeX82 runtime final adjustments, specifies test-only whole-chain and
no-panic evidence, and requires a separate Pro review before any complete state
symbol. The production caller remains blocked, as do visibility and all
integration surfaces.

Completion design Pro review `6a93f688-9360-83e8-bcbd-25848721b9bf`
returned `PROCEED_PRIVATE_TFM_WHOLE_ORACLE` at confidence 0.93. It authorizes
only a test-only whole-chain driver with exact single-owner native witnesses
and independently modeled multi-defect generated cases. Current production AST
counts remain 7/0/7; the production marker remains blocked. See
`docs/evidence/tex-tfm-completion-design-pro-closure-v1.md`.

The completion-hardening whole-chain oracle is test-only and GREEN. It checks
83/83 exact native outcomes with typed payloads and effective v4 owners, plus
512 multi-defect staged-order cases and 512 arbitrary byte/size cases under
bounded `catch_unwind`. Final test-bearing source SHA-256 is
`45d1e8b576752981c46142935e40e32311747c804b8d84911ae27fd9d51bcb1d`;
the reviewed production prefix is unchanged and AST counts remain 7/0/7. The
production marker remains blocked. Prospective RED and GREEN identities are in
`docs/evidence/tex-tfm-whole-oracle-tdd-red-v1.md`.

Whole-oracle closure review `6a93fc44-71f8-83ee-ba6a-f4df2fa5bc1c`
returned `PROCEED_PRIVATE_TFM_ZERO_RULE_MARKER` at confidence 0.91. It
authorizes only the private zero-rule marker and an exact AST transition from
7/0/7 to 8/0/8 after prospective compile/registry RED. The marker must be
root-private, read-free, single-field, and zero-caller; the
production caller remains blocked. See
`docs/evidence/tex-tfm-whole-oracle-pro-closure-v1.md`.

The private zero-rule completion marker is implemented with exactly one
`ParameterCheckedTfm` predecessor field and one read-free shorthand
construction. Structural policy is GREEN at 8/0/8 and rejects body/signature,
field, visibility, derive/impl, alias/macro, unsafe, and alternate-constructor
mutants. Validator source SHA-256 is
`b9404150ae8b5e450fb4c0facb2fedff27cbc784cc602c4e0b50d5b5c4a6c56b`;
policy SHA-256 is
`6fce21c7c47e172d315f5b74bb20194ad0f131020d3958bed0ff675863ea91cc`.
The production caller remains blocked. See
`docs/evidence/tex-tfm-completion-marker-tdd-red-v1.md`.

Exact-TFM implementation-review 제출은 shared broker startup 종료로 chat creation 전에
실패했고, 후속 session probe는 `prior_exit_type=crashed`를 보고했다. UUID/verdict가 없으므로
approval/rejection으로 해석하지 않는다. 선행 architecture verdict가 허용한 additive substrate만
커밋했으며, logical font definition/effective scale/TFM hash를 묶는 current-font owner와
magnification owner의 새 readiness review 전에는 W3, source-visible font/`\mag`, snapshot
schema/capability, epoch 6을 시작하지 않는다.

2026-08-26 replacement implementation review
`6a8db2a7-dd74-83ee-851b-4749f3f3fbd4`는 confidence 0.96의
`REVISE_BOUNDARY`를 반환했다. Selected-field offset/range/indexing, TeX82
`store_scaled`, signed fix word, exact-frame hash와 per-input resource bound에는 독립 결함을
찾지 않았고, source-visible loader가 broad `parse_tfm` success를 native validity로 오해할 수
있는 public contract를 high finding으로 판정했다. Full validator를 지금 구현하는 것은
authoritative bad-TFM branch inventory가 없는 상태에서 범위를 잘못 넓히므로 거부하고, 먼저
exact-frame dimension-subset 이름으로 좁히도록 선택했다.

Strict TDD로 unresolved `dimension_subset` compile RED를 확인한 뒤 public API를
`dimension_subset::extract_exact_frame -> ExactTfmDimensionMetrics`로 옮겼다. Error/hash도
`ExtractError::ExactFrameLengthMismatch`와 `exact_frame_content_hash`로 scope를 드러내고,
`parse_tfm`/`TfmParseError` compatibility alias는 남기지 않았다. 새 boundary 회귀는 native가
허용하는 trailing word를 exact-frame policy로 거부하고, native가 거부하는 unrelated
`fontdimen2` 손상에서도 selected dimension extraction이 성공함을 함께 고정한다. `np=0`
zero-fill과 broad-symbol compile-fail doctest까지 포함해 기존 6개 exact test, 새 4개 boundary
test, doctest 2개가 green이고 산술/hash golden은 바뀌지 않았다. Fresh full Python policy
80/80, tex-fonts 11/11, tex-vm 681 lib와 모든 integration, tex-checkpoint 68 lib와 모든 target,
latexd lib 239/239, package/canonical workspace Clippy와 rustfmt/diff check도 green이다.

이 수정은 API confusion만 닫는다. Complete font-load validation은 여전히 open이며,
source-visible loader 전 별도 review는 pinned TeX82/pdfTeX loader source의 모든 bad-TFM branch,
trailing policy, immutable input bytes와 raw hash/extracted fields를 하나로 묶는 opaque validated
artifact, validate/extract TOCTOU 방지와 failure-atomic owner commit을 승인해야 한다. 따라서
`ARCH-016`과 W3는 source loading 관점에서 계속 blocked이고, VM/font owner/`\mag`/snapshot/
capability/hash/writer/epoch에는 변화가 없다.

2026-08-26 magnification-owner readiness review
`6a8dbcc6-b010-83ee-8957-5cc4b352f136`는 confidence 0.94의
`PROCEED_MAG_OWNER`를 반환했다. 선택된 MAG1은 source-unreachable prerequisite만 구현한다.
Requested magnification은 Eqtb/SaveStack에서 arbitrary `i32`로 group되고, 첫 preparation 때만
`1..=32768`을 검증한다. Prepared magnification latch는 group되지 않으며, 이후 incompatible
request는 기존 prepared 값을 유지하고 requested owner를 global correction한다. Epoch은 5,
writer는 `LegacyOnly`로 유지하고, source `\mag`/true-unit scanner/font owner와 W3 activation은
계속 금지한다.

Production GREEN 전 native Phase 0는 기존 scan-context oracle을 22개에서 26개 fresh INITEX
process로 확장했다. 32768의 첫 preparation은 성공해 `1truept=2000sp`, 32769는 첫 use에서
diagnose 후 1000으로 correction된다. 2000 preparation 뒤 requested 1000의 두 번째 use는
incompatible diagnostic과 함께 2000을 유지한다. Negative `\globaldefs` 아래 local group에서
준비한 2000 latch는 group 밖에서도 남고, 다음 group의 correction도 global로 남는다. Exact
diagnostic/observation/exit/source hash fixture와 readiness 5/5, pinned pdfTeX oracle이 green이다.
다음 구현은 optional `VmMagnificationStateV1`, `state.magnification.v1`, semantic hash frame,
atomic reader/restore와 non-default `LegacyOnly` refusal까지로 제한하고, 완료 뒤 mandatory Pro
implementation review를 통과해야 한다.

MAG1 implementation은 `f158376`, `075650a`, `129894a`의 세 coherent unit으로 완료했다.
`RequestedMagnification(i32)`은 default 1000의 grouped owner이고,
`PreparedMagnification`은 `1..=32768`만 표현하는 non-grouped latch다. Assignment는 latch를
변경하지 않으며, preparation만 illegal first request를 global 1000으로, incompatible later
request를 기존 prepared 값으로 correction한다. 이 전이는 EqKey 끝에 추가한 전용
`MagnificationRequested` key/value를 사용하고 기존 IntegerParameter V1을 바꾸지 않는다.

Optional `VmMagnificationStateV1 { requested_layers, prepared_effective }`는 exact scope depth,
nonempty family, canonical root default 생략과 prepared range를 VM/interner mutation 전에
검증한다. Local 1000과 requested/prepared mismatch는 보존되고, restore/unwind 뒤에도 latch는
group되지 않는다. `state.magnification.v1`은 family presence에서만 파생되고,
`vm.magnification-state.v1` fingerprint frame은 layer/request/latch 변경을 모두 구분한다.
Absent state는 기존 legacy bytes/hash를 보존하고, present state는 `LegacyOnly` writer에서
capability를 포함한 lane mismatch로 거부된다. Replay는 새 VM hash와 checkpoint ID를 함께
rekey한 경우만 안전하며 이후 state mutation은 다시 거부된다. Epoch 5, source nonactivation,
W3/ARCH-016 block은 유지된다.

Mandatory implementation review `6a8dc94a-1e08-83ee-bf6c-0ca00a8b68d6`는 confidence
0.97의 `REVISE_MAG1`을 반환했다. 핵심 finding은 optional `mathcode_state`와
`delcode_state`가 동일한 untagged DTO framing을 공유해, dormant tokens가 capability set을
동일하게 유지하는 경우 field substitution이 같은 VM hash/checkpoint ID를 가질 수 있다는
것이다. Strict RED는 동일 DTO를 두 family 사이에 옮긴 뒤 hash와 replay-safe 판정이 모두
변하지 않는 것을 재현했다.

`c1db9f8`은 magnification-bearing snapshot에만 fingerprint V3을 선택하고
`eqtb.mathcode.table-v1`/`eqtb.delcode.table-v1` family tag를 추가했다. 요청/래치 3개와 두
code-table family의 literal V3 golden, cross-family hash 및 replay substitution 회귀가 green이다.
Legacy, generic V1, dimension-only V2는 byte-for-byte frozen이며, 그 기존 일반적 ambiguity는
범위를 넓혀 재키하지 않고 `ARCH-017`로 분리했다. `e4f917c`은 zero-root-scope precedence,
nested unknown/duplicate field rejection, nonempty interner atomicity와 prepared latch 뒤 illegal
request가 `Illegal`이 아니라 `Incompatible`인 branch를 고정한다. Full tex-checkpoint 74 lib/all
targets와 tex-vm 684 lib/all targets가 green이다.

Closure review `6a8dd287-ca6c-83e8-abf2-4ca5827a8d97`는 confidence 0.96의
`APPROVE_MAG1`을 반환했다. V3 tag가 원래 must-fix collision을 닫고 replay consumer까지 stale
identity를 거부하며, rootless restore preflight evidence가 조건부 atomicity finding을 닫았다고
판정했다. Generic V1/V2 ambiguity는 MAG1 blocker가 아닌 `ARCH-017` residual이다. `d8d914e`은
모든 현재 optional family와 dormant-only capability를 포함한 composite V3 literal golden,
independently-restorable family substitution, 고유 token-register control sequence가 rootless
failure에서 target interner에 들어가지 않는 witness까지 추가했다. Reason-coded replay telemetry는
production versioned writer 전 observability gate로 남는다.

Exact closure HEAD에서 decisive V3/replay와 frozen legacy/V1/V2 tests, tex-checkpoint 75 lib/all
targets, MAG1 restore 5/5, latexd lib 239/239, canonical workspace lib/bins Clippy,
rustfmt/diff가 green이다. 따라서 dormant MAG1 owner/persistence unit은 closed다. 이 승인은
`\mag`, true units, current-font/W3, writer activation, epoch 6을 승인하지 않는다. 다음
architecture work는 `ARCH-016` complete TFM validation 또는 별도 reviewed current-font owner
readiness 중 먼저 증거가 충분한 prerequisite를 선택해야 한다.

2026-08-22 W2.5 implementation-review 제출 두 번은 live browser/auth preflight가 중간에
통과했음에도 shared broker가 chat creation 전 startup에서 종료되어 UUID/verdict를 만들지
못했다. 이를 approval/rejection으로 해석하지 않는다. 다음 gate는 W2.5 evidence를 기반으로
source-unreachable prerequisite owners, widened atomic W3, 또는 revised capability/epoch sequence
중 하나를 고르는 새 plan/readiness review다. 그 판정 전에는 production `\mag`, font owner,
dimension scanner, `\hangindent` builtin과 epoch 6을 구현하지 않는다.

Control-sequence slice closeout 뒤 남은 non-blocking follow-up은 generated public JSON
project/restore/project property와 restore time/RSS 측정 뒤 별도 versioned resource-limit
결정이다. Production `Vm::restore` 정적 guard와 non-empty interner/deep-layer malformed
restore atomicity 회귀는 완료됐다. 남은 항목들은 M13.3의 다음 assignment-class
migration과 독립적으로 수행할 수 있다.

이전된 assignment는 공통 Eqtb `assign()` 경로에서 local 이전 값을
SaveStack에 한 번 저장하고 global assignment 시 pending restore를 취소한다.
Control-sequence module-base 암묵적 global 규칙은 CS scope resolver에만
남기며 register/catcode에는 적용하지 않는다.

완료 조건:
- 모든 assignment class의 local/global/nested/restore test green
- old split register/scope restore path 제거
- Eqtb persistent root와 state hash 제공

### M13.4 Streaming Mouth And Token Origin

상태: `in progress`

현재 구현:
- production VM은 현재 catcode를 읽는 streaming `Mouth::next_token()`을
  사용하고 input continuation에 mouth cursor를 보존한다.
- file/revision-aware `TokenOrigin`과 interned expansion arena는 남아 있다.

- production `run_plain()`에서 eager whole-document `lex_plain()`을 제거한다.
- `InputStack`이 character source와 token-list cursor를 함께 관리한다.
- `Mouth::next_token()`이 현재 Eqtb catcode로 다음 token 하나만 만든다.
- `\makeatletter`/`\makeatother` lexer special case를 제거한다.
- token은 file/revision/span 또는 expansion/generated origin을 갖는다.
- 실제 expansion stack은 interned arena로 관리한다.

완료 조건:
- runtime catcode가 아직 읽지 않은 문자에 반영됨
- macro token list는 나중 catcode로 retokenize되지 않음
- input file/byte cursor와 expansion provenance가 restore 후 동일

### M13.5 Macro, Prefix, And Command Model

상태: `in progress`

현재 구현:
- full macro parameter text와 delimited argument를 보존한다.
- `\long` paragraph policy, `\protected` full-expansion deferral,
  `\outer` forbidden scanner contexts, snapshot/`\ifx` flag identity가
  실행 의미로 연결돼 있다.
- malformed-parameter structured diagnostic, expandable/unexpandable command
  split, `EngineState`/`NestFrame` 통합은 남아 있다.

- macro가 parameter count가 아니라 full parameter text와 replacement
  token-list ID를 보존한다.
- delimited argument와 balanced/runaway scan을 구현한다.
- `\long`, `\outer`, `\protected`, `\global`을 prefix scanner가 모은다.
- expandable/unexpandable command를 분리한다.
- core TeX, semantic adapter, compatibility command를 별도 variant로 둔다.
- Eqtb/input/expansion/condition/nest/alignment/page/font/aux/io/compat를
  하나의 `EngineState`로 묶는다.
- vertical/internal-vertical/horizontal/restricted-horizontal/math
  `NestFrame`을 두어 paragraph와 math boundary를 실행 상태로 결정한다.

완료 조건:
- delimited/long/protected/outer/global-prefixed fixture green
- `\edef`, `\noexpand`, `\unexpanded` behavior 고정
- compatibility 명령 추가가 core primitive match를 계속 키우지 않음
- text/space/paragraph/math boundary가 explicit mode를 사용

### M13.6 VM-Owned SemanticSink

상태: `in progress`

현재 구현:
- text/space/paragraph, math 일부, heading, citation/reference/label/link,
  environment/list, page break, float/caption/graphic, table 일부가 VM 실행
  event로 scanner recovery를 대체한다.
- footnote slice는 `\footnote`, `\footnotemark`/`\footnotetext`,
  `\tablefootnote`까지 완료됐다. 본문 inline/math event를 transaction으로
  보존하고, detached mark identity와 snapshot/replay를 함께 검증한다.
- front-matter slice는 `\title`, `\author`, `\date`, `\maketitle`뿐 아니라
  `\affil`/`\affiliation`/`\institute`, `\email`, `\keywords`, `\pacs`까지
  VM 실행 event로 이전됐다. article/mini-kernel/authblk/LLNCS/REVTeX/WACV
  bridge, conditional, alias, override, macro-expanded author separator/note,
  provenance, continuation replay, compact IR/display-list golden을 함께
  검증한다.
- ICML slice는 `\icmltitle`, 두 인자 `\icmlauthor`/`\icmlaffiliation`/
  `\icmlcorrespondingauthor`, `\icmlkeywords`,
  `\printAffiliationsAndNotice`를 실행 기반으로 처리한다. `icmlYYYY.sty`는
  preview shim으로 격리하며 affiliation label을 visible text로 내보내지
  않고 conditional/macro/override, snapshot replay, IR/display-list 경계를
  검증한다.
- direct bibliography slice는 실행된 `thebibliography` 안의 `\bibitem`과
  mini-kernel `\latexdbibitem` bridge까지 완료됐다. conditional, macro,
  alias, override, environment depth, nested semantic capture, invocation/key
  provenance, continuation snapshot, compact IR/display-list golden을 함께
  검증한다.
- legacy `\bibliography`와 optioned `\printbibliography`도 실제 실행된
  occurrence만 local `jobname.bbl`을 읽고 구조화된 bibliography event를
  만든다. false conditional/override에서는 `.bbl`을 읽지 않으며 macro
  provenance, input dependency, occurrence ordering, jobname snapshot/restore를
  검증한다.
- non-visible bibliography metadata slice는 `\addbibresource`,
  `\bibliographystyle`, `\nocite`, `\defcitealias`의 실제 실행이 옵션과
  인자를 소비하도록 이전됐다. direct/macro/`\let` alias, user override,
  continuation replay, IR/display-list 비누출을 검증한다. 이 slice는 실행
  및 visibility 경계만 소유하며 resource 등록, style 선택, `nocite`
  inclusion, citation alias의 semantic aux 모델링은 아직 남아 있다.
- bibliography punctuation/delimiter slice는 `\addcomma`, `\addcolon`,
  `\addsemicolon`, `\adddot`, `\adddotspace`, `\isdot`, dash/slash helper,
  `\bibopen...`/`\bibclose...`를 VM 실행 text로 이전했다. macro/`\let`,
  conditional, override, continuation replay, IR/display-list와 literal
  brace 보존을 검증한다.
- explicit bibliography spacing slice는 `\addspace`, `\addabbrvspace`,
  `\addnbspace`, `\addthinspace`, `\addlowpenspace`, `\addhighpenspace`를
  VM 실행 space로 이전했다. punctuation의 `attach_next` 정책과 raw-source
  whitespace gap, capture on/off legacy output 일치도 함께 검증한다.
- bibliography state-helper visibility slice는 `\newunit`, `\finentry`,
  `\unspace`, `\nopunct`, `\urlprefix`의 space/no-output behavior를 VM
  실행으로 이전했다. 이 단계는 raw command 비누출만 보장하며 biblatex
  punctuation tracker와 conditional punctuation fidelity는 아직 남아 있다.
- common one-argument bibliography wrapper slice는 `\mkbibquote`,
  `\mkbibparens`, `\mkbibbrackets`, `\mkbibbraces`, common style/name
  wrapper, `\mkbibsuperscript`/`\mkbibsubscript`, `\enquote`, `\parentext`를
  VM 실행으로 이전했다. optional star, nesting, macro/`\let`, conditional,
  override, continuation replay, IR/display-list를 검증한다. style과
  super/subscript는 현재 visible text 및 attachment만 보존하며 구조화된
  typography/layout 의미는 아직 만들지 않는다.
- bibliography string slice는 `\bibstring`의 실제 실행이 optional star와
  완전 확장된 key를 소비하고 `andothers`를 `et al`로 lookup하도록
  이전했다. unknown key의 readable fallback, capture on/off, macro/`\let`,
  conditional, override, continuation replay, IR/display-list를 검증한다.
- bibliography field-wrapper visibility slice는 `\bibinfo{field}{value}`와
  `\bibfield{field}{value}`의 실제 실행이 field selector를 확장 없이
  소비하고 value token list만 재실행하도록 이전했다. capture off,
  nested wrapper, macro/`\let`, conditional, override, continuation replay,
  IR/display-list와 기존 aux citation-field regression을 검증한다. field
  metadata를 VM semantic event로 만드는 작업은 아직 남아 있다.
- bibliography identifier visibility slice는 `\doi{value}`와
  `\eprint{value}`를 transparent one-argument VM wrapper로 이전했다.
  capture off, nested wrapper, macro/`\let`, conditional, override,
  continuation replay, IR/display-list와 DOI/eprint aux citation regression을
  검증한다. hyperlink annotation과 identifier semantic node는 아직 없다.
- natbib year-suffix visibility slice는 `\natexlab{value}`와
  `\NAT@exlab{value}`를 attached transparent VM wrapper로 이전했다.
  `@`가 letter인 정상 tokenization과 raw `.bbl`에서 `\NAT` + `@exlab`로
  분리되는 기본 catcode 경로를 모두 실행하며, `\newblock`과 함께 raw
  markup이 출력에 남지 않게 한다. capture off, macro/`\let`, conditional,
  override, continuation replay, IR/display-list, internal compiler smoke를
  검증한다. 저장된 `.bbl` source는 replay/debugging을 위해 원문 그대로
  유지하고 실행 output과 semantic aux projection만 정규화한다.
- phantom visibility slice는 `\phantom{...}`, `\hphantom{...}`,
  `\vphantom{...}`을 typed VM primitive로 이전했다. 실제 실행된 인자를
  보이지 않게 소비하고 invocation 전체를 suppression range로 기록해
  내부 citation/reference/math scanner recovery event도 남기지 않는다.
  capture on/off, macro/`\let`, conditional, override, input-boundary replay,
  mini-kernel snapshot/mounted input, IR/display-list, focused production
  smoke를 검증한다. 현재 단계는 visibility만 소유하며 phantom box의
  width/height/depth와 인자 내부 TeX side effect는 아직 Layout IR로
  모델링하지 않는다.
- bibliography case-wrapper visibility slice는 `\NoCaseChange{...}`,
  `\MakeSentenceCase{...}`, `\MakeTitleCase{...}`와 optional star를
  transparent VM wrapper 실행으로 이전했다. capture on/off, raw `.bbl`,
  macro/`\let`, conditional, override, input-boundary replay,
  IR/display-list, focused production smoke를 검증하고 인접한 source text를
  임의로 띄우지 않는다. 이 단계는 wrapper 실행과 visibility만 소유하며
  실제 sentence/title case 변환과 locale-aware capitalization은 아직
  구현하지 않는다. 저장된 `.bbl`은 원문 그대로 유지한다.
- no-output state-helper slice는 `\leavevmode`와 `\unskip`을 typed VM
  primitive로 이전했다. `\leavevmode`는 command leakage 없이 실행되고,
  `\unskip`은 현재 legacy linear output, 직전 executed `Space` event,
  구조화된 table cell의 trailing whitespace를 제거한다. capture on/off,
  raw `.bbl`, macro/`\let`, conditional, override, input-boundary replay,
  IR/display-list, focused production smoke를 검증한다. 이는 아직 실제
  horizontal-mode 진입이나 hlist glue 제거가 아니며, checkpoint 전에 이미
  외부화된 output prefix를 다시 수정하지 않는다.
- bibliography box-wrapper slice는 `\framebox`, `\makebox`, `\raisebox`,
  `\parbox`를 서명별 typed VM primitive로 이전했다. bracket형 옵션과
  치수 인자를 비가시 metadata로 소비하고 body만 정상 token queue에서
  실행하며, `framebox/makebox`의 picture-mode `(width,height)[position]`
  형식도 처리한다. mini-kernel의 부정확한 wrapper macro는 제거했다.
  capture on/off, raw `.bbl`, macro/`\let`, conditional, override,
  input-boundary replay, IR/display-list, focused production smoke를 검증한다.
  실제 box geometry, alignment, raise, dimension evaluation은 아직 LayoutIr
  의미가 아니다.
- visible text-symbol slice는 `\textquotesingle`, `\textquotedbl`,
  `\textless`, `\textgreater`, `\textbar`, `\slash`를 canonical name과
  visible character를 가진 typed VM primitive로 이전했다. control-word
  뒤 source whitespace를 임의로 복원하지 않아 다음 문자에 올바르게
  붙인다. capture on/off, raw `.bbl`, macro/`\let`, conditional, override,
  input-boundary replay, IR/display-list, focused production smoke를 검증한다.
  이는 font encoding이나 glyph-level symbol layout을 모델링하지 않는다.
- text-script wrapper slice는 `\textsuperscript{...}`와
  `\textsubscript{...}`를 typed VM primitive로 이전했다. visible body는
  정상 token queue에서 실행하고 outermost wrapper depth와 pending
  word-boundary state를 snapshot에 보존해 연속 script는 붙이고 뒤의
  단어만 분리한다. mini-kernel의 compatibility macro는 제거했으며 사용자
  정의는 계속 builtin보다 우선한다. capture on/off, raw `.bbl`,
  macro/`\let`, conditional, override, active-wrapper input-boundary replay,
  IR/display-list, focused production smoke와 exact-output composite smoke를
  검증한다. 이는 visible text attachment만 소유하며 실제 script
  typography와 baseline shift는 Math/LayoutIr 작업이다.
- full biblatex localization table과 capitalization/plural variant,
  package-specific multi-argument/style bibliography wrapper, 아직
  bridge되지 않은 profile command, 일부 math/table/wrapper text는 scanner
  recovery이며 family별 이전을 계속한다.

M13.4의 file-aware token origin과 expansion record로 `StableEventId`를 먼저
도입하고 sequence와 분리한다. stable anchor는 file/token fingerprint,
expansion chain, semantic role, local ordinal을 사용하며 byte offset
단독 hash는 금지한다.

이벤트 이전 순서:
1. text/space/paragraph
2. inline/display math boundary
3. heading/title
4. citation/reference/label/link
5. environment/list/footnote/direct bibliography
6. float/caption/graphic
7. table/alignment
8. generic/class/ICML profile metadata
9. `\bibliography`/`\printbibliography` materialization
10. non-visible bibliography metadata execution
11. bibliography punctuation/delimiter execution
12. explicit bibliography spacing execution
13. bibliography state-helper visibility execution
14. common one-argument bibliography wrapper execution
15. bibliography string lookup execution
16. bibliography field-wrapper visibility execution
17. bibliography DOI/eprint visibility execution
18. natbib year-suffix visibility execution
19. phantom wrapper visibility execution
20. bibliography case-wrapper visibility execution
21. no-output state-helper execution
22. bibliography box-wrapper visibility execution
23. visible text-symbol execution
24. text-script wrapper attachment execution

각 slice는 conditional/macro-generated divergence test, actual execution emit,
실제 expansion provenance, legacy scanner differential, production switch,
scanner rule demotion 순서로 직접 완료한다.

완료 조건:
- `run_plain()`이 whole-source scanner event를 authoritative stream으로
  사용하지 않음
- replay/cancel에서 event 중복 없음
- 모든 production event가 producer/confidence/dependency를 명시

### M13.7 Snapshot V2

상태: `in progress`

현재 구현:
- semantic sink state, active capture cursor, input continuation과 event prefix가
  snapshot/replay에 포함된다.
- 완전한 `ContinuationCheckpoint`, persistent roots, diagnostic/dependency
  transaction cursor는 남아 있다.

- safe preamble 전용 `FormatSnapshot`
- 완전 실행 재개용 `ContinuationCheckpoint`
- Eqtb/save/input/conditional/expansion/nest/alignment/page/font/aux/io state
- dependency/event/diagnostic cursor와 next stable ID state
- sink `mark/rollback/commit`
- persistent Eqtb/token/font/aux root

가장 중요한 gate:

```text
full build
==
checkpoint restore + replay
```

비교 대상은 event, SemanticDocumentIr, diagnostics, dependency trace, aux,
LayoutIr, PageDisplayList, write state다.

### M13.8 SemanticDocumentIr V3 And LayoutIr

상태: `planned`

- `DocumentIr`의 역할을 semantic IR로 명시하고 migration alias를 허용한다.
- 모든 node에 `IrMeta`/stable `NodeId`/event range/semantic hash/dependency를
  둔다.
- heading/caption/bibliography/table cell/link content를 공통
  `InlineContent`로 보존한다.
- inline/display math는 VM이 만든 같은 `MathFragment`를 사용한다.
- builder의 여러 active field를 하나의 frame stack으로 통합한다.
- builder가 diagnostics와 event-to-node map을 함께 반환한다.
- 별도 `LayoutIr`에 glyph/HBox/VBox/rule/glue/kern/penalty/discretionary/
  insert/mark/link/image node를 둔다.

완료 조건:
- nested inline semantics가 문자열로 평탄화되지 않음
- builder mismatch가 구조화 진단을 냄
- SemanticDocumentIr와 hlist/vlist LayoutIr 경계가 분리됨
- replayed event stream에서 같은 semantic IR을 재구축할 수 있음

## M13.B: Actual Browser Output Lane

이 lane은 의미 기반 재구축과 독립적으로 즉시 진행할 수 있다.

### M13.B0 PDF Bootstrap

- WASI가 이미 만든 `output.pdf`를 PDF.js 또는 iframe fallback으로 표시한다.
- `extracted_text` 48줄과 fake `wasi-page-*` visible preview를 제거한다.
- failed build는 last-good PDF를 유지한다.

### M13.B1 Compiler-Owned Pages

- `/workspace/pages.json`과 `/workspace/build-meta.json`
- compiler-owned page ID/order/size/hash/source span/diagnostics
- browser asset manifest
- browser가 ID나 geometry를 생성하지 않음

### M13.B2 Display-List Page Renderer

- `P0.3a` implemented/focused-green:
  - schema v2 `BrowserFontAsset`과 normalized glyph command
  - bundled face의 used-glyph deduplication과 bounded Type1 outline extraction
  - exact identity/coverage가 맞는 run의 positioned SVG path
  - known-empty whitespace와 missing glyph를 구분하고 mismatch/missing 시
    whole-run CSS fallback
  - WASI PDF의 bundled TeX font selection
  - deterministic raw/gzip/Brotli budget과 SHA-256 identity
  - 별도 명령으로 환경을 기록하는 fresh-process Node compile 표본
- Canvas/SVG가 positioned glyph/rule/image/link op를 소비
- changed page만 교체
- exact bundled outline font 사용
- PDF.js는 final-output 비교 및 fallback으로 유지

완료 조건:
- 브라우저와 PDF page count/geometry/content 일치
- 수식/표/그림 fixture screenshot이 실제 조판 결과를 검증
- preview 문제와 compiler/layout 문제를 분리해 진단 가능

## M14: Native TeX Math

M14는 M13.3~M13.6의 실행 기반과 font substrate 위에서 시작한다. 상세
모델과 fidelity gate는
[`docs/math-rendering-plan.md`](./docs/math-rendering-plan.md)
를 따른다.

### M14.0 Hermetic Classic Fonts

- native `KpathseaFontResolver`와 WASI `BundledFontResolver`
- license-audited `cmr`, `cmmi`, `cmsy`, `cmex` manifest
- TFM/VF width/height/depth/italic/lig-kern/next-larger/extensible/math params
- native/WASI face/metric parity

폰트 resolver와 metric parser는 M13 core lane과 파일 소유권이 겹치지
않으므로 먼저 병렬 진행할 수 있다.

### M14.1 VM-Owned MathList

- inline/display 공통 noad/math item model
- mathcode/delcode/family/slot
- 8개 style
- scripts/fraction/radical/accent/fence/choice/glue/kern/box/alignment/error
- 실제 VM expansion provenance와 local recovery

선행조건: M13.3~M13.6 완료.

### M14.2 Fixed-Point Math Layout

- atom class와 Bin-to-Ord
- 전체 spacing table
- scripts/fractions/operators/radicals/accents/extensible delimiters
- glyph/rule/axis/source mapping PageDisplayList
- formula crop registered IoU `>= 0.90`와 geometry tolerance

선행조건: M14.0과 M14.1 완료.
추가 선행조건: M13.8의 renderer-neutral LayoutIr boundary.

### M14.3 LaTeX/AMS Structures

- matrix/cases/array/aligned/gathered/split/align/equation tags
- 공통 alignment/box 엔진
- 기능 단위 package compatibility matrix
- no-op shim을 지원으로 집계하지 않음

### M14.4 Unicode/OpenType MATH

- MATH constants, accents, math kern, variants/assemblies
- logical text/glyph ID/cluster
- XeTeX/LuaTeX/`unicode-math` 별도 profile
- renderer backend는 layout 결정을 하지 않음

## M14.I: Browser Incremental Lane

### M14.I0 Worker Isolation

M13.B0 이후 병렬 가능:
- Web Worker
- revision ordering/cancellation/coalescing
- last-good preview

이 단계는 UI isolation이며 semantic incremental로 표시하지 않는다.

### M14.I1 Persistent CompilerSession

선행조건: M13.7 Snapshot v2 equivalence.

- one-shot WASI `_start` 대신 persistent session ABI
- project/VM/checkpoint/dependency/page/font/aux ownership
- preamble/shipout/input boundary safe checkpoints

### M14.I2 Replay And Stable Tail

- VM semantic-state hash
- page/display-list hash
- dependency read set
- aux/write/mark/float state
- engine/profile/font/layout schema key

모두 같을 때만 tail을 재사용한다. page hash 단독 일치는 충분하지 않다.

## M15: Document Fidelity

- 일반 HBox/VBox/rule/glue/kern/penalty/insert/mark/whatsit
- math array와 text table이 공유하는 alignment 엔진
- `tabular`, `\halign`, span/rule/width distribution, long-table page split
- graphics size/trim/viewport/clip/rotation과 browser-safe asset 처리
- color/link/destination/annotation
- footnote/float/column/page penalty/output-routine compatibility
- visible behavior 기반 package compatibility corpus

WASI에서 외부 변환기가 필요한 형식은 명시적으로 진단하고 native-only
성공을 browser parity로 집계하지 않는다.

## Direct Commit Order

1. `P0.3a` closeout evidence와 truthful plan rebaseline
2. V2 exit criterion을 path/test별 green/red/missing으로 고정
3. scanner RawFallback/Diagnostic characterization과 opaque `EventOrigin` write
   boundary 도입 — `f06bcdf` landed
4. 기존 migrated family를 typed origin으로 이전하고, `new()` call site를
   실제 producer/consumer별로 분류 — 전체 112개 inventory 완료
5. production family typed migration과 layered static guard는 완료
   (`776d604`, `75a79d5`). incidental fixture 이전 뒤 두 public raw constructor와
   24개 contract call을 함께 제거했고, 구조 guard와 legacy JSON read fixture를
   보강했다 (`247a647`, `80ca0e2`, `0940368`); serialized `Command`, lossy
   `Fallback`/low 의미는 별도 audit 전 유지
6. 7개 family의 location-only overlap 공통화와 네 family insertion anchor의
   origin metadata 분리는 `decccd7`, `694a0ee`에 landed. bibliography anchor도
   source geometry로 분리됐고 (`4c24516`), footnote sequence identity audit/fix도
   닫혔다 (`ba9424d`). M13.2의 남은 all-family suppression closeout을 완료
7. control-sequence behavior characterization — 기존 grouping/global/
   `\globaldefs`/snapshot tests green
8. 기존 layered scope representation을 semantics 변경 없이 bounded
   `ControlSequenceScopes` module/API로 격리 — `94d277e` landed
9. production owner 이전 전 M13.3 independence differential/compatibility/
   changed-path/added-symbol guard 추가 — `2289907`, `fe6b4df`, `d9cdf02` landed
10. control-sequence definition/`\let` 한 owner를 기존 serialized snapshot
    shape와 replay behavior를 유지해 Eqtb/SaveStack으로 이전 — `f66cdbf`,
    `c640efb`, `775cc22` landed
11. remaining assignment class를 이전하고 persistent root/state hash 구현
12. M13.4 identity ADR 승인 뒤 source registry shadow mode, lexical origin,
    expansion/scoped command identity, readers-first snapshot capability,
    validated internal `ExecutedSourceSlice` 순서로 구현
13. streaming Mouth와 macro/command boundary를 구현한 뒤 EngineState와
    execution mode/nest 통합
14. M13.6 family별 bounded recovery/SemanticSink migration; scanner state parity,
    legacy snapshot policy, zero divergence/fallback 뒤 최종 retirement
15. Snapshot v2와 transactional replay
16. SemanticDocumentIr metadata/frame builder와 LayoutIr
17. MathList/수식 layout/AMS/OpenType 순서

Public event identity/schema와 shared diagnostic contract는 위 critical path에
끼워 넣지 않고 각각 별도 Pro/schema review와 readers-first adapter migration으로
진행한다.

8번은 전체 52,200줄 split 완료를 한 batch로 요구하지 않는다. 즉시 필요한
control-sequence state family부터 기계적으로 격리하고, backing ownership을
바꾸는 9번과 별도 work unit/rollback boundary로 유지한다. 새 V6/V7 feature
family는 이 dependency spine이 닫힐 때까지 동결하고 기존 slice는
characterization evidence로 보존한다.

브라우저 PDF/pages와 font resolver는 disjoint file lane에서 병렬 진행할 수
있다. persistent session은 Snapshot v2보다 먼저 시작하지 않는다.

## CI Gates

현재 `.github/workflows/ci.yml`의 실제 gate는 stable Rust/web/E2E, external
component diff, push-only licensed corpus와 renderer benchmark다. 아래 목록은
현재 gate와 future target을 함께 적은 것이며, 구현되지 않은 StableEventId,
MathList, persistent session용 항목을 현재 CI가 이미 보장한다고 해석하지
않는다.

### Default

- VM module unit/characterization tests
- local/global assignment와 catcode/input provenance
- macro parameter/prefix expansion
- event producer/confidence/sequence goldens과 origin 도입 뒤 stable-ID goldens
- event-to-IR mapping과 builder recovery
- format/continuation snapshot equivalence
- browser PDF/pages artifact
- bundled ten-face outline audit와 actual WASI PDF font-resource parity
- compact font/native-WASI parity

### Push

- broader VM/IR/checkpoint/internal compiler tests
- conditional/macro/package interaction
- selected AMS/alignment/package fixtures
- external-engine differential artifact
- browser source-span/E2E checks; screenshot baseline은 아직 future target

### Nightly/Manual

`.github/workflows/nightly.yml`이 매일 밤과 수동으로 다음을 실행한다.

- ignored long test: bundled arXiv smoke, eager와 live mutation test, live preview
  policy test 두 개, CC0 oracle. test마다 job이 하나이고 mutation seed는 run마다 다르다.
- daemon 하나에 고정된 edit 64개를 적용하는 performance/cache sweep. 합성 문서를
  쓰고 결과를 이전 run과 비교하며, 실패로 처리하는 한도는 없다.

licensed paper corpus 전체는 companion repository `latexd-tests`의 CI가 매주 월요일에
`full` tier로 실행한다.

다음은 아직 실행하는 workflow가 없는 future target이다.

- randomized group/assignment/macro/math grammar
- 모든 safe boundary checkpoint/replay stress
- Unicode/OpenType profile

## Parallelization Lanes

### Lane A: VM Core

순차 전용:
- `tex-vm` module split
- Eqtb/SaveStack
- Mouth/expansion/macro
- SemanticSink
- Snapshot

같은 VM module family를 두 작업자가 동시에 수정하지 않는다.

### Lane B: Browser Delivery

M13 core와 병렬 가능:
- `web/apps/viewer`
- `crates/latexd-wasi`
- PDF/pages/display-list browser adapter

### Lane C: Font Substrate

M13 core와 병렬 가능:
- `tex-fonts`
- hermetic font manifest와 fixture

### Lane D: Event/IR

VM event family가 준비된 순서대로 제한적 병렬:
- `tex-render-model`
- `tex-layout/document_ir_builder`
- event/IR goldens

### Lane E: Math Layout And Oracle

M14.0/M14.1 이후:
- `tex-math-model`
- `tex-math-layout`
- math atlas/differential harness

## External Oracle Lane

- pdfTeX/Tectonic은 classic execution/geometry oracle
- XeTeX/LuaTeX은 Unicode/OpenType oracle
- engine/package/font version을 manifest에 고정
- external final output과 internal fast preview를 UI/artifact에서 명시
- reference source는 파일별 라이선스 확인 전 복사하지 않고, 기본은
  behavioral oracle와 독립 구현

## 금지 방향

- whole-source scanner pattern을 production semantics로 계속 확장
- eager lexing을 유지한 채 runtime catcode를 흉내냄
- register locality를 type별 map에서 따로 수정
- `\long`/`\outer`/`\protected`를 no-op으로 유지
- scanner event에 high confidence 자동 부여
- event sequence나 byte offset을 stable identity로 사용
- input/conditional/nest/sink cursor 없는 불완전 snapshot
- sink transaction 없이 replay
- MathList를 execution-generated event보다 먼저 구현
- `normalized_text`를 수식 배치에 사용
- semantic IR과 hlist/vlist LayoutIr를 합침
- 매 요청 fresh VM을 incremental로 표기
- package no-op shim을 지원으로 집계
