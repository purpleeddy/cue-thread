"""Synthetic MT regression probes for development only. Regex hits do not establish translation quality."""

import argparse
import json
import re
import sys
from collections import Counter, defaultdict
from pathlib import Path

from . import manifest, score

# Keep each parallel sentence pair on one line. The first unit or name is the reference.
# fmt: off
MEASUREMENTS = (
    ("ms|milliseconds", "ms|밀리초", 25, "The median response time fell to {}.", "응답 시간 중앙값이 {}로 줄었습니다."),
    ("seconds|sec|s", "초", 1, "Can we cut the startup time to {}?", "시작 시간을 {}로 줄일 수 있을까요?"),
    ("minutes|mins|min", "분", 1, "Give the backup another {}.", "백업이 끝날 때까지 {} 더 기다려 주세요."),
    ("hours|hrs|h", "시간", 1, "The access token expires in {}.", "액세스 토큰은 {} 뒤에 만료됩니다."),
    ("days", "일", 1, "We keep deleted files for {}.", "삭제한 파일은 {} 동안 보관해요."),
    ("weeks", "주", 1, "The pilot will run for {}.", "시범 운영 기간은 {}입니다."),
    ("months", "개월|달", 1, "Can we extend the contract by {}?", "계약을 {} 연장할 수 있나요?"),
    ("%|percent|per cent", "%|퍼센트", 0.1, "The refund rate is down to {}.", "환불률이 {}까지 내려갔어요."),
    ("percentage points|percentage point|%p", "%포인트|퍼센트 포인트|%p", 0.1, "Retention rose by {}.", "유지율이 {} 올랐습니다."),
    ("dollars|USD", "달러|미국 달러", 125, "We saved {} on hosting.", "호스팅 비용을 {} 절약했어요."),
    ("won|KRW", "원", 1250, "The delivery fee came to {}.", "배송비는 {} 나왔습니다."),
    ("bytes", "바이트", 16, "The header takes up {}.", "헤더 크기는 {}입니다."),
    ("KB|kB|kilobytes", "KB|kB|킬로바이트", 32, "Keep each thumbnail under {}.", "썸네일 크기를 {} 미만으로 맞춰 주세요."),
    ("MB|megabytes", "MB|메가바이트", 50, "The installer alone is {}.", "설치 파일만 {}입니다."),
    ("GB|gigabytes", "GB|기가바이트", 0.5, "Is {} enough for the cache?", "캐시 용량은 {}면 충분할까요?"),
    ("TB|terabytes", "TB|테라바이트", 1, "We still have {} free on the server.", "서버에 아직 {} 남아 있어요."),
    ("Mbps|megabits per second", "Mbps|메가비트/초", 10, "Upload speed peaked at {}.", "최고 업로드 속도는 {}였습니다."),
    ("MB/s|megabytes per second", "MB/s|메가바이트/초", 20, "The disk read speed reached {}.", "디스크 읽기 속도가 {}까지 나왔어요."),
    ("Hz|hertz", "Hz|헤르츠", 10, "The new display supports {}.", "새 디스플레이는 {}까지 지원합니다."),
    ("kHz|kilohertz", "kHz|킬로헤르츠", 4, "We recorded the sample at {}.", "녹음 샘플링 주파수는 {}입니다."),
    ("fps|frames per second", "fps|프레임/초", 5, "Can we cap the preview at {}?", "미리보기 프레임 속도를 {}로 제한할까요?"),
    ("pixels|px", "픽셀|px", 2, "Set the left margin to {}.", "왼쪽 여백을 {}로 설정해 주세요."),
    ("mm|millimeters|millimetres", "mm|밀리미터", 0.5, "Leave a gap of {} between panels.", "패널 사이에 {} 간격을 두세요."),
    ("cm|centimeters|centimetres", "cm|센티미터", 1, "The prototype is {} wide.", "시제품의 너비는 {}입니다."),
    ("meters|metres|m", "미터|m", 1, "Do we need {} of cable?", "케이블이 {} 필요할까요?"),
    ("km|kilometers|kilometres", "km|킬로미터", 1, "The sites are {} apart.", "두 현장 사이의 거리는 {}입니다."),
    ("grams|g", "그램|g", 5, "The new case weighs {} less.", "새 케이스는 무게가 {} 줄었어요."),
    ("kg|kilograms", "kg|킬로그램", 0.5, "Limit each package to {}.", "포장 단위당 무게는 {}까지로 제한해 주세요."),
    ("watts|W", "와트|W", 5, "The monitor draws {}.", "모니터 소비 전력은 {}입니다."),
    ("volts|V", "볼트|V", 1, "The board needs {}.", "보드에 필요한 전압은 {}입니다."),
    ("liters|litres|L", "리터|L", 1, "We used {} of coolant.", "냉각제를 {} 사용했어요."),
    ("boxes", "상자|박스", 5, "Could we ship {} today?", "오늘 {} 출고할 수 있을까요?"),
)

COMPONENTS = (
    ("API gateway", "API 게이트웨이"),
    ("load balancer", "로드 밸런서|부하 분산기"),
    ("reverse proxy", "리버스 프록시|역방향 프록시"),
    ("web server", "웹 서버"),
    ("authentication server|auth server", "인증 서버"),
    ("mail server|email server", "메일 서버|이메일 서버"),
    ("message broker", "메시지 브로커"),
    ("search cluster", "검색 클러스터"),
    ("payment gateway", "결제 게이트웨이|지불 게이트웨이"),
    ("billing service", "청구 서비스|과금 서비스"),
    ("notification service", "알림 서비스"),
    ("recommendation engine", "추천 엔진"),
    ("file server", "파일 서버"),
    ("database proxy", "데이터베이스 프록시|DB 프록시"),
    ("image processor|image processing service", "이미지 처리 서비스|이미지 프로세서"),
    ("streaming server", "스트리밍 서버"),
    ("translation service", "번역 서비스"),
    ("logging service", "로깅 서비스|로그 서비스"),
    ("metrics collector|metric collector", "메트릭 수집기|지표 수집기|메트릭 컬렉터"),
    ("chat server", "채팅 서버"),
    ("monitoring agent", "모니터링 에이전트"),
    ("build server", "빌드 서버"),
    ("deployment service", "배포 서비스"),
    ("backup server", "백업 서버"),
)

# Check both the component and the detail. A correct noun alone cannot pass the case.
DETAILS = (
    ("error rate", "오류율|에러율", "Did the error rate for the {} go up?", "{} 오류율이 올랐나요?"),
    ("memory usage", "메모리 사용량", "Memory usage on the {} doubled.", "{} 메모리 사용량이 두 배가 됐어요."),
    ("CPU usage|CPU utilization", "CPU 사용률|CPU 사용량", "How high was CPU usage on the {}?", "{} CPU 사용률이 얼마나 높았나요?"),
    ("health check|health checks|status check|status checks", "상태 검사|상태 확인|상태 체크|헬스 체크", "The {} failed its health check.", "{} 상태 검사에 실패했습니다."),
    ("rollback plan|rollback plans", "롤백 계획|복구 계획", "Do we have a rollback plan for the {}?", "{} 롤백 계획이 있나요?"),
    ("maintenance window|maintenance time|maintenance period", "점검 시간|점검 기간|유지 보수 시간|유지 보수 기간|유지 보수 창", "Let's move the maintenance window for the {}.", "{} 점검 시간을 옮기죠."),
    ("release notes|release note", "릴리스 노트|출시 노트", "Who wrote the release notes for the {}?", "{} 릴리스 노트는 누가 썼나요?"),
    ("configuration file|config file", "설정 파일|구성 파일", "Please share the config file for the {}.", "{} 설정 파일을 공유해 주세요."),
    ("log level|logging level", "로그 수준|로그 레벨|로깅 수준", "Can we change the log level on the {}?", "{} 로그 수준을 바꿀 수 있나요?"),
    ("security patch", "보안 패치", "The {} needs a security patch.", "{}에 보안 패치가 필요합니다."),
    ("source code", "소스 코드", "Where is the source code for the {}?", "{} 소스 코드는 어디에 있나요?"),
    ("unit tests|unit test|unit testing", "단위 테스트|유닛 테스트", "Please add unit tests for the {}.", "{} 단위 테스트를 추가해 주세요."),
    ("integration test|integration tests", "통합 테스트|통합 시험", "The {} passed the integration test.", "{} 통합 테스트를 통과했습니다."),
    ("test environment", "테스트 환경|시험 환경", "Did you check the {} in the test environment?", "테스트 환경에서 {} 동작을 확인했나요?"),
    ("production|live environment", "운영 환경|프로덕션|실서비스", "We restarted the {} in production.", "운영 환경에서 {} 재시작을 마쳤어요."),
    ("deployment pipeline", "배포 파이프라인", "Let's review the deployment pipeline for the {}.", "{} 배포 파이프라인을 살펴보죠."),
    ("service account", "서비스 계정", "Which service account does the {} use?", "{}에서 어떤 서비스 계정을 쓰나요?"),
    ("error logs|error log", "오류 로그|에러 로그", "I checked the error logs for the {}.", "{} 오류 로그를 확인했어요."),
    ("alert threshold|alarm threshold|notification threshold", "알림 임계값|경보 임계값", "Raise the alert threshold for the {}.", "{} 알림 임계값을 높여 주세요."),
    ("uptime", "가동 시간|가동률|업타임", "How do we measure uptime for the {}?", "{} 가동 시간은 어떻게 측정하나요?"),
    ("dependency|dependencies", "의존성|종속성|종속 항목", "A dependency of the {} changed.", "{} 의존성이 바뀌었습니다."),
    ("version number", "버전 번호", "Can you confirm the version number of the {}?", "{} 버전 번호를 확인해 주실래요?"),
)

NEGATIONS = (
    ("Do not send the draft.", "초안은 보내지 마세요.",
     r"\b(?:do not|don['’]t|never)\s+send\b", r"(?:보내|전송하)지\s*(?:마|말|않)"),
    ("We haven't approved the budget.", "예산은 아직 승인하지 않았어요.",
     r"(?:\bnot|n['’]t)\s+(?:yet\s+)?(?:been\s+)?approved?\b", r"승인(?:하지\s*않|되지\s*않)|미승인"),
    ("Nobody joined the call.", "통화에 아무도 참여하지 않았습니다.",
     r"\bno(?:body|\s+one)\s+(?:joined|participated in|took part in)\s+(?:the\s+)?call\b",
     r"(?:통화에는?\s*아무도|아무도\s*통화에는?)\s*(?:참여|참석)하지\s*않"),
    ("The key is no longer valid.", "이 키는 더 이상 유효하지 않아요.",
     r"(?:\bno longer|\bnot|n['’]t)\s+valid\b|\b(?:is|became)\s+invalid\b", r"유효하지\s*않|무효(?:입니다|가\s*되|화)"),
    ("Never share this link.", "이 링크는 절대 공유하지 마세요.",
     r"\b(?:never|do not|don['’]t)\s+share\b", r"공유(?:하지\s*(?:마|말|않)|\s*금지)"),
    ("We cannot restore the file.", "파일을 복원할 수 없습니다.",
     r"\b(?:cannot|can not|can['’]t|unable to)\s+(?:restore|recover|be restored|be recovered)\b",
     r"복[원구](?:할\s*수\s*없|가?\s*불가)"),
    ("No payment is required.", "결제할 필요가 없습니다.",
     (r"\b(?:no payment (?:is )?|payment (?:is not|isn['’]t) )(?:required|needed|necessary)\b"
     r"|\bno need to (?:pay|make a payment)\b|\b(?:do not|don['’]t) (?:need|have) to pay\b"),
     r"(?:결제|지불|납부)(?:(?:[은는이가]|할)?\s*(?:필요(?:[가는]?\s*없|하지\s*않)|불필요)|하지\s*않아도\s*됩)"),
    ("The update isn't mandatory.", "업데이트는 필수가 아닙니다.",
     r"(?:\bnot|n['’]t)\s+(?:mandatory|required|compulsory)\b|\b(?:is|are)\s+optional\b",
     r"필수(?:\s*사항)?[은는이가]?\s*아(?:니|닙|님)|선택\s*사항(?:입니다|이에요|이다|$)"),
)

DEADLINES = (
    ("Submit the report by Friday.", "금요일까지 보고서를 제출하세요.", r"by (?:this )?Friday", r"금요일\s*까지"),
    ("We need approval before noon.", "정오 전에 승인이 필요해요.", r"before (?:noon|12 pm)", r"정오\s*이?전"),
    ("Please reply within 48 hours.", "48시간 이내에 회신해 주세요.", r"within 48 hours", r"(?<!\d)48\s*시간\s*(?:이내|안)"),
    ("Finish the audit by March 14.", "3월 14일까지 감사를 마치세요.", r"by March 14(?:th)?\b", r"(?<!\d)3월\s*14일\s*까지"),
    ("Wait until Monday to deploy.", "월요일까지 배포를 기다리세요.", r"until Monday", r"월요일\s*까지"),
    ("The offer expires at midnight.", "이 제안은 자정에 만료됩니다.", r"at midnight", r"자정.*만료"),
    ("Lock the schedule by 5 p.m.", "오후 5시까지 일정을 확정하세요.", r"\bby (?:5\s*p\.?m|17:00)\b", r"(?<!\d)(?:오후\s*5|17)시\s*까지"),
    ("Back up the data before April 2.", "4월 2일 전에 데이터를 백업하세요.", r"before April 2(?:nd)?\b", r"(?<!\d)4월\s*2일\s*이?전"),
)

NAMES = (
    ("Mina|Mi na", "미나", "{} will lead the review.", "{} 씨가 검토를 맡습니다."),
    ("Jiho|Ji ho", "지호", "Can you invite {} to the demo?", "시연에 {} 씨를 초대해 주실래요?"),
    ("Yuri|Yu ri", "유리", "I'll ask {} about the invoice.", "청구서 건은 {} 씨에게 물어볼게요."),
    ("Junho|Jun ho", "준호", "The estimate came from {}.", "{} 씨가 견적을 보내 왔어요."),
    ("Sarah|Sara", "사라|세라", "Has {} seen the new design?", "{} 씨는 새 디자인을 봤나요?"),
    ("Daniel", "다니엘", "Please forward the notes to {}.", "{} 씨에게 회의록을 전달해 주세요."),
    ("Alex", "알렉스", "{} found the missing order.", "{} 씨가 누락된 주문을 찾았어요."),
    ("Emma", "엠마|에마", "Let's wait for {} to join.", "{} 씨가 들어올 때까지 기다리죠."),
)

CORRECTIONS = (
    ("Reserve {} seats, sorry, make that {} seats.", "좌석은 {}석, 아니, {}석 예약해 주세요.", 13, 30, "seats", "좌석|석"),
    ("We sold {} tickets, sorry, I mean {} tickets.", "표는 {}장, 아니, {}장 팔렸어요.", 50, 15, "tickets", "표|티켓"),
    ("Order {} boxes, sorry, make that {} boxes.", "상자는 {}개, 아니, {}개 주문해 주세요.", 16, 60, "boxes", "상자|박스"),
    ("It took {} minutes, sorry, {} minutes.", "{}분, 아니, {}분 걸렸어요.", 80, 18, "minutes|mins|min", "분"),
    ("We need {} licenses, sorry, I mean {} licenses.", "라이선스는 {}개, 아니, {}개 필요해요.", 25, 35, "licenses|licences", "라이선스|라이센스"),
    ("The total is {} dollars, sorry, {} dollars.", "합계는 {}달러, 아니, {}달러입니다.", 42, 24, "dollars|USD", "달러"),
    ("Set the limit to {} users, sorry, make that {} users.", "사용자는 {}명, 아니, {}명까지로 제한해 주세요.", 10, 100, "users|user limit", "사용자|이용자|유저"),
    ("Allow {} seconds, sorry, I mean {} seconds.", "{}초, 아니, {}초 정도 여유를 두세요.", 120, 20, "seconds|sec|s", "초"),
)

PASSTHROUGH = (
    ("Can everyone see my screen?", "제 화면이 다들 보이시나요?"),
    ("Let's take a short break.", "잠깐 쉬었다가 하죠."),
    ("Please keep the camera off.", "카메라는 꺼 두세요."),
    ("I posted the link in the chat.", "채팅에 링크를 올렸어요."),
    ("The total is $2,500.", "합계는 2,500달러입니다."),
    ("Open the PDF on page 12.", "PDF 12쪽을 열어 주세요."),
    ("Did we agree on 3:30?", "세 시 반에 만나기로 했나요?"),
    ("That's all for today.", "오늘 회의는 여기까지입니다."),
)
# fmt: on


def first(options):
    return options.split("|")[0]


# The lab applies re.I to every check. Symbols can change meaning with case.
UNIT_SYMBOLS = frozenset(
    [
        "ms",
        "s",
        "h",
        "%p",
        "KB",
        "kB",
        "MB",
        "GB",
        "TB",
        "Mbps",
        "MB/s",
        "Hz",
        "kHz",
        "mm",
        "cm",
        "m",
        "km",
        "g",
        "kg",
        "W",
        "V",
        "L",
    ]
)
SMALL_NUMBERS = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
]


def alternatives(options):
    words = []
    for word in options.split("|"):
        if word in UNIT_SYMBOLS:
            words.append(f"(?-i:{re.escape(word)})")
        else:
            words.append(re.escape(word).replace(r"\ ", r"[\s-]*"))
    return "(?:" + "|".join(words) + r")(?![a-z0-9])"


def term(options):
    return r"(?<![a-z0-9])" + alternatives(options)


def korean_name(options):
    # Permit attached honorifics and particles, but not a longer name or noun.
    return r"(?<![가-힣])" + term(options) + r"(?=(?:씨|님)?(?:에게서?|한테|[은는이가을를의와과도])?(?![가-힣]))"


def english_terms(component, detail):
    variants = component.split("|")
    plural = [s[:-1] + "ies" if s.endswith("proxy") else s + "s" for s in variants]
    noun = term("|".join(variants + plural))
    attribute = term(detail)
    if first(detail) == "alert threshold":
        # Keep both parts of the detail even when the component intervenes.
        reverse = rf"\bthreshold for (?:the )?(?:{noun}\s+)?(?:alerts|alarms|notifications)\b"
        attribute = rf"(?:{attribute}|{reverse})"
    return noun, attribute


def measurement(value, units, english):
    number = f"{value:,.1f}".removesuffix(".0")
    unit = first(units)
    literal = number + (" " if english and unit != "%" else "") + unit
    digits = re.escape(number).replace(",", ",?")
    amount = digits
    if english and number.isdigit() and int(number) < len(SMALL_NUMBERS):
        # Each probe has one quantity. Don't take "two" out of "twenty-two" or "point two".
        compound = r"twenty|thirty|forty|fifty|sixty|seventy|eighty|ninety|hundred|thousand|million|billion|point|minus"
        word = SMALL_NUMBERS[int(number)]
        amount = rf"(?:{digits}|\A(?:(?!\b(?:{compound})\b)\D)*\b{word}\b)"
    pattern = amount + r"\s*" + alternatives(units)
    if not english and unit in ("MB/s", "Mbps"):
        name = "메가바이트" if unit == "MB/s" else "메가비트"
        pattern = rf"(?:{pattern}|(?<![가-힣])초당\s*{digits}\s*{name})"
    if unit == "상자":
        boxes = alternatives(units)
        pattern = rf"(?:{digits}\s*(?:개의?\s*)?{boxes}|{boxes}[는은]?\s*{digits}\s*개)"
    if unit in ("dollars", "달러", "won", "원"):
        prefix = r"(?:\$|USD)" if unit in ("dollars", "달러") else "(?:₩|KRW)"
        pattern = rf"(?:{pattern}|{prefix}\s*{digits}(?![a-z0-9]|[.,]\d))"
    return literal, r"(?<![\d.,−-])" + pattern + r"(?!\s*(?:/|per\b|포인트|points?))"


def correction_units(old, new, english, korean):
    # Require the corrected amount to retain its unit. A noun may also introduce
    # both counts ("the boxes ...") or be elided after a final bare number.
    if first(english) in ("dollars", "minutes", "seconds"):
        return measurement(new, english, True)[1], measurement(new, korean, False)[1]
    noun = term(english)
    left = rf"(?<!\d){new}\s*{alternatives(english)}|{noun}.*(?<!\d)(?:{old}(?!\d)|{new}(?=\s*(?:[.,!?]|$)))"
    right = r"(?<![가-힣])" + alternatives(korean)
    if first(english) == "users":
        right += rf"|(?<!\d){new}\s*명"
    return left, right


def examples():
    for en_unit, ko_unit, scale, en, ko in MEASUREMENTS:
        for n in (2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 14, 15, 16, 18, 20, 24):
            a, left = measurement(n * scale, en_unit, True)
            b, right = measurement(n * scale, ko_unit, False)
            yield "number", en.format(a), ko.format(b), [("number", left, right)]
    for a, b in COMPONENTS:
        for c, d, en, ko in DETAILS:
            noun, attribute = english_terms(a, c)
            detail = term(d)
            if first(c) == "maintenance window":
                detail += "(?!구)"
            checks = [("term", noun, term(b)), ("term", attribute, detail)]
            yield "term", en.format(first(a)), ko.format(first(b)), checks
    for en, ko, left, right in NEGATIONS:
        yield "negation", en, ko, [("negation", left, right)]
    for en, ko, left, right in DEADLINES:
        yield "deadline", en, ko, [("number", left, right)]
    for a, b, en, ko in NAMES:
        yield "name", en.format(first(a)), ko.format(first(b)), [("term", term(a), korean_name(b))]
    for en, ko, old, new, english, korean in CORRECTIONS:
        correction = rf"(?<![\d.,−-]){old}(?!\d|[.,]\d).*{{}}.*(?<![\d.,−-]){new}(?!\d|[.,]\d)"
        left = correction.format(r"(?:\b(?:sorry|I mean|make that|correction)\b|[,;:—–-]\s*no\s*[,;:—–-])")
        right = correction.format(r"(?:아니|정정|말고|죄송)")
        a, b = correction_units(old, new, english, korean)
        yield "correction", en.format(old, new), ko.format(old, new), [("number", left, right), ("term", a, b)]
    for en, ko in PASSTHROUGH:
        yield "passthrough", en, ko, [("term", re.escape(en), re.escape(ko))]


def cases():
    for i, (condition, en, ko, rules) in enumerate(examples()):
        group = f"synthetic-{condition}-{i:04d}"
        texts = {"en": en, "ko": ko}
        for source, target in (("en", "ko"), ("ko", "en")):
            if condition == "passthrough":
                target = source
            checks = []
            for kind, left, right in rules:
                patterns = {"en": left, "ko": right}
                checks.append({"kind": kind, "turn": 0, "source": patterns[source], "target": patterns[target]})
            # TranslationHistory expires 15 s after the previous end. No context across probes.
            start = i * 30_000
            yield {
                "id": f"{group}-{source}-{target}",
                "group": group,
                "condition": condition,
                "split": "development",
                "source": source,
                "target": target,
                "reference": texts[target],
                "turns": [{"start_ms": start, "end_ms": start + 4_000, "text": texts[source]}],
                "checks": checks,
            }


DIRECTIONS = ("en-ko", "ko-en", "en-en", "ko-ko")
LABEL = {"synthetic_regression": True, "split": "development"}
I1 = {name: m for name, m in manifest.RESEARCH.items() if m.get("translator") == "hyi1"}


def route(items, direction):
    source, target = direction.split("-")
    return [c for c in items if (c["source"], c["target"]) == (source, target)]


def export(directory):
    items = list(cases())
    manifest.cases_for(items, directory, "development", {"mt"})
    directory.mkdir(mode=0o700, parents=True)
    payload = {**LABEL, "cases": items}
    (directory / "cases.json").write_text(json.dumps(payload, ensure_ascii=False) + "\n", encoding="utf-8")
    counts = {}
    for direction in DIRECTIONS:
        subset = route(items, direction)
        counts[direction] = len(subset)
        with (directory / f"{direction}.jsonl").open("x", encoding="utf-8") as stream:
            for case in subset:
                print(json.dumps(case["turns"][0], ensure_ascii=False), file=stream)
    return {**LABEL, "counts": counts}


def assess(case, row, peer=None, *, i1=None):
    manifest.require(not row.get("input", {}).get("initial_context_turns"), "Unexpected MT context")
    fingerprint = peer.get("input", {}).get("source_fingerprint") if peer is not None else None
    model = None
    if i1 is not None:
        pin = I1[i1]
        model = {"translator": pin["translator"], "files": {pin["path"]: pin["sha256"]}}
    else:
        manifest.require(row.get("translator") != "hyi1", "Specify the expected i1 checkpoint")
    result, (translation,) = score.mt(case, [row], paired_fingerprint=fingerprint, model=model)
    counts = result["counts"]
    checks = result["checks"]
    if case["source"] == case["target"]:
        checks = {"verbatim": counts["exact_passthrough"] == 1}
    counts["matched"] = int(all(checks.values()) and not counts["replacement_chars"])
    return counts, checks, translation["target_text"]


def evaluate(direction, path, baseline=None, *, i1=None, baseline_i1=None):
    manifest.require(not baseline_i1 or baseline is not None, "Expected a baseline file")
    groups = defaultdict(Counter)
    regressions = []
    streams = [score.lines(path)]
    if baseline is not None:
        streams.append(score.lines(baseline))
    for case, row, *prior in zip(route(cases(), direction), *streams, strict=True):
        counts = groups[case["condition"]]
        current, checks, text = assess(case, row, prior[0] if prior else None, i1=i1)
        counts.update(current)
        if not prior:
            continue
        previous = prior[0]
        old, before, old_text = assess(case, previous, row, i1=baseline_i1)
        counts.update(
            baseline_matched=old["matched"],
            changed=int(text != old_text),
            improved=int(current["matched"] > old["matched"]),
            lost_matches=int(current["matched"] < old["matched"]),
        )
        if any(value and not checks[k] for k, value in before.items()) or any(
            current[k] > old[k] for k in ("translation_errors", "uncertain", "untranslated", "replacement_chars")
        ):
            counts["regressed"] += 1
            regressions.append(case["id"])
    result = {**LABEL, "direction": direction, "conditions": groups}
    if i1 or baseline_i1:
        result.update(i1=i1, baseline_i1=baseline_i1)
    if baseline is not None:
        result["regressions"] = regressions
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("export", help="Write cases.json and four timed JSONL inputs").add_argument(
        "directory", type=Path
    )
    check = commands.add_parser("score", help="Count matched probes by condition for one --eval-translate output")
    check.add_argument("direction", choices=DIRECTIONS)
    check.add_argument("output", type=Path)
    check.add_argument("--baseline", type=Path, help="Compare paired outputs and fail on any lost check")
    check.add_argument("--i1", choices=I1, help="Verify this i1 checkpoint in every output row")
    check.add_argument("--baseline-i1", choices=I1, help="Verify the i1 checkpoint in the baseline")
    args = parser.parse_args(argv)
    try:
        result = (
            export(args.directory)
            if args.action == "export"
            else evaluate(args.direction, args.output, args.baseline, i1=args.i1, baseline_i1=args.baseline_i1)
        )
        print(json.dumps(result))
        return 1 if result.get("regressions") else 0
    except (OSError, ValueError, TypeError, AttributeError, KeyError) as error:
        print(f"{type(error).__name__} during {args.action}. Check paths, direction and rows.", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
