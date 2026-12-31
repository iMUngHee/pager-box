#!/bin/bash
# Capture the debug app with synthetic mail. The driver exits at end of input.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --locked --features driver
target=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/.local/bin" dist
cat >"$work/.local/bin/pager" <<'PAGER'
#!/bin/sh
case "$1" in
  attach|alias) ;;
  wait) sleep 3; echo timeout ;;
  ls)
    python3 - <<'PY'
import datetime, json
now = datetime.datetime.now(datetime.timezone.utc)
rows = [
    ("release", "GPU를 반납했습니다."),
    ("result", "미리보기 3장을 저장했습니다."),
    ("update", "두 시안 중 어느 쪽이 더 읽기 편한가요?\n\n첫 번째는 글자가 크고, 두 번째는 여백이 넓습니다."),
    ("failure", "빌드가 멈췄습니다. 다시 실행할까요?\n\n**검사 12개 중 11개 통과**\n\n마지막 검사에서 응답을 기다리다 시간이 초과됐습니다."),
]
print(json.dumps([dict(id=i, origin_store="example", origin_id=i,
    sender_label=name, reply_to=name, reply_session=name,
    created_at=(now-datetime.timedelta(minutes=5-i)).isoformat(),
    state="waiting", event_kind=kind, body=body)
    for i, ((kind, body), name) in enumerate(zip(rows, ["compute", "images", "layout", "build"]), 1)]))
PY
    ;;
  *) exit 1 ;;
esac
PAGER
chmod 700 "$work/.local/bin/pager"
export HOME="$work" PATH="$work/.local/bin:$PATH"
export PAGER_DB="$work/sample.db" PAGER_BOX_SESSION=sample
export GPUI_KIT_DRIVER=stdin
"$target/debug/pager-box" <<'DRIVER'
wait 1500
screenshot dist/inbox.png
key shift-j
type 두 번째 시안으로 해 주세요.
wait 300
screenshot dist/reply.png
DRIVER
