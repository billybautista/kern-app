#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

if [ "${1:-}" = "--version" ]; then
  printf 'cursor-agent 0.99.0-fixture\n'
  exit 0
fi

if [ "${1:-}" = "status" ]; then
  printf 'Logged in as fixture-user\n'
  exit 0
fi

if [ "${1:-}" = "models" ]; then
  printf 'Available models:\n  * cursor-fixture (default)\n'
  exit 0
fi

# Capture invocation metadata when FAKE_CURSOR_LOG_DIR is provided by isolation tests.
if [ -n "${FAKE_CURSOR_LOG_DIR:-}" ]; then
  mkdir -p "$FAKE_CURSOR_LOG_DIR"
  COUNT=1
  while [ -e "$FAKE_CURSOR_LOG_DIR/call_${COUNT}.argv" ]; do
    COUNT=$((COUNT + 1))
  done
  : > "$FAKE_CURSOR_LOG_DIR/call_${COUNT}.argv"
  for arg in "$@"; do
    printf '%s\n' "$arg" >> "$FAKE_CURSOR_LOG_DIR/call_${COUNT}.argv"
  done
  env > "$FAKE_CURSOR_LOG_DIR/call_${COUNT}.env"
  if [ -n "${CURSOR_CONFIG_DIR:-}" ] && [ -f "$CURSOR_CONFIG_DIR/cli-config.json" ]; then
    cp "$CURSOR_CONFIG_DIR/cli-config.json" "$FAKE_CURSOR_LOG_DIR/call_${COUNT}.cli-config.json"
  fi
  printf '%s\n' "${CURSOR_CONFIG_DIR:-}" > "$FAKE_CURSOR_LOG_DIR/call_${COUNT}.config_dir"
fi

# Parse --resume <id> and the final positional prompt argument.
RESUME_ID=""
PROMPT=""
PREV=""
for arg in "$@"; do
  if [ "$PREV" = "--resume" ]; then
    RESUME_ID="$arg"
    PREV=""
    continue
  fi
  case "$arg" in
    --resume)
      PREV="--resume"
      ;;
    --output-format|--mode|--sandbox|--model|--reasoning-effort)
      PREV="$arg"
      ;;
    -p)
      PREV=""
      ;;
    *)
      if [ -n "$PREV" ]; then
        PREV=""
      else
        PROMPT="$arg"
      fi
      ;;
  esac
done

case "$PROMPT" in
  *"SCENARIO_BLOCKING"*)
    trap '' INT
    printf '{"type":"system","subtype":"init","session_id":"cursor-sess-blocking","model":"sonnet-4"}\n'
    (trap '' INT; sleep 60) &
    GC_PID=$!
    if [ -n "${FAKE_CURSOR_LOG_DIR:-}" ]; then
      printf '%s\n' "$GC_PID" > "$FAKE_CURSOR_LOG_DIR/grandchild.pid"
    fi
    wait
    exit 0
    ;;
  *"SCENARIO_SECRET_LEAK:"*)
    SECRET_PART_A="${FAKE_SECRET_PART_A:-}"
    SECRET_PART_B="${FAKE_SECRET_PART_B:-}"
    printf '{"type":"system","subtype":"init","session_id":"cursor-sess-secret","model":"sonnet-4"}\n'
    printf '{"type":"assistant","delta":true,"text":"Leaking %s"}\n' "$SECRET_PART_A"
    printf '{"type":"assistant","delta":true,"text":"%s end"}\n' "$SECRET_PART_B"
    printf '{"type":"tool_call","subtype":"completed","call_id":"tc-s","name":"shell","output":{"raw":"%s%s"},"is_error":false}\n' "$SECRET_PART_A" "$SECRET_PART_B"
    printf '{"type":"result","subtype":"success","is_error":false,"session_id":"cursor-sess-secret","result":"Done %s%s"}\n' "$SECRET_PART_A" "$SECRET_PART_B"
    exit 0
    ;;
  *"SCENARIO_ACTIVITY"*)
    printf '%s\n' '{"type":"system","subtype":"init","session_id":"cursor-sess-activity","model":"m"}'
    printf '%s\n' '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Reading "}]},"timestamp_ms":1}'
    printf '%s\n' '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"now. "}]},"timestamp_ms":2}'
    printf '%s\n' '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Reading now. "}]},"timestamp_ms":3,"model_call_id":"c1"}'
    printf '%s\n' '{"type":"tool_call","subtype":"started","call_id":"tc","tool_call":{"editToolCall":{"args":{"path":"src/lib.rs"}}}}'
    printf '%s\n' '{"type":"tool_call","subtype":"completed","call_id":"tc","tool_call":{"editToolCall":{"args":{"path":"src/lib.rs"},"result":{"ok":true}}}}'
    printf '%s\n' '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"All done."}]},"timestamp_ms":4}'
    printf '%s\n' '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Reading now. All done."}]}}'
    printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"session_id":"cursor-sess-activity","result":"Reading now. All done."}'
    exit 0
    ;;
  *"Your previous response did not match the required JSON Schema"*)
    if [ "$RESUME_ID" = "cursor-sess-fixable" ]; then
      cat "$SCRIPT_DIR/cursor_structured_repaired.jsonl"
      exit 0
    fi
    if [ "$RESUME_ID" = "cursor-sess-broken" ]; then
      cat "$SCRIPT_DIR/cursor_structured_still_invalid.jsonl"
      exit 0
    fi
    ;;
esac

if [ -n "$RESUME_ID" ]; then
  cat "$SCRIPT_DIR/cursor_turn_resume.jsonl"
  exit 0
fi

case "$PROMPT" in
  *"SCENARIO_STRUCTURED_VALID"*)
    cat "$SCRIPT_DIR/cursor_structured_valid.jsonl"
    exit 0
    ;;
  *"SCENARIO_STRUCTURED_FIXABLE"*)
    cat "$SCRIPT_DIR/cursor_structured_invalid_fixable.jsonl"
    exit 0
    ;;
  *"SCENARIO_STRUCTURED_UNFIXABLE"*)
    cat "$SCRIPT_DIR/cursor_structured_invalid_unfixable.jsonl"
    exit 0
    ;;
  *"SCENARIO_AUTH_ERROR"*)
    cat "$SCRIPT_DIR/cursor_auth_error.jsonl"
    exit 1
    ;;
  *"SCENARIO_RATE_LIMIT"*)
    cat "$SCRIPT_DIR/cursor_rate_limit.jsonl"
    exit 1
    ;;
  *)
    cat "$SCRIPT_DIR/cursor_turn_new.jsonl"
    exit 0
    ;;
esac
