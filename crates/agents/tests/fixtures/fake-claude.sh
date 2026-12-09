#!/bin/sh
set -eu

if [ "${1:-}" = "--version" ]; then
  printf '1.2.3 (Claude Code)\n'
  exit 0
fi

if [ "${1:-}" = "auth" ] && [ "${2:-}" = "status" ]; then
  printf 'Logged in as fixture-user\n'
  exit 0
fi

# Parse CLI flags for logging and scenario behavior.
SETTINGS_PATH=""
MCP_CONFIG_PATH=""
RESUME_ID=""
JSON_SCHEMA=""
MODEL="claude-sonnet-4-5"
PREV=""
for arg in "$@"; do
  if [ -n "$PREV" ]; then
    case "$PREV" in
      --settings) SETTINGS_PATH="$arg" ;;
      --mcp-config) MCP_CONFIG_PATH="$arg" ;;
      --resume) RESUME_ID="$arg" ;;
      --json-schema) JSON_SCHEMA="$arg" ;;
      --model) MODEL="$arg" ;;
    esac
    PREV=""
    continue
  fi
  case "$arg" in
    --settings|--mcp-config|--resume|--json-schema|--model|--effort|--input-format|--output-format|--permission-prompt-tool|--setting-sources|--append-system-prompt|--tools|--disallowedTools|--add-dir)
      PREV="$arg"
      ;;
  esac
done

CALL_PREFIX=""
if [ -n "${FAKE_CLAUDE_LOG_DIR:-}" ]; then
  mkdir -p "$FAKE_CLAUDE_LOG_DIR"
  COUNT=1
  while [ -e "$FAKE_CLAUDE_LOG_DIR/call_${COUNT}.argv" ]; do
    COUNT=$((COUNT + 1))
  done
  CALL_PREFIX="$FAKE_CLAUDE_LOG_DIR/call_${COUNT}"
  : > "${CALL_PREFIX}.argv"
  for arg in "$@"; do
    printf '%s\n' "$arg" >> "${CALL_PREFIX}.argv"
  done
  env > "${CALL_PREFIX}.env"
  printf '%s\n' "$$" > "${CALL_PREFIX}.pid"
  printf '%s\n' "$SETTINGS_PATH" > "${CALL_PREFIX}.settings_path"
  if [ -n "$SETTINGS_PATH" ] && [ -f "$SETTINGS_PATH" ]; then
    cp "$SETTINGS_PATH" "${CALL_PREFIX}.settings.json"
  fi
  if [ -n "$MCP_CONFIG_PATH" ] && [ -f "$MCP_CONFIG_PATH" ]; then
    cp "$MCP_CONFIG_PATH" "${CALL_PREFIX}.mcp.json"
  fi
  : > "${CALL_PREFIX}.stdin"
fi

SESSION_ID="${RESUME_ID:-claude-sess-001}"
TURN_COUNT=0

log_stdin() {
  if [ -n "$CALL_PREFIX" ]; then
    printf '%s\n' "$1" >> "${CALL_PREFIX}.stdin"
  fi
}

while IFS= read -r line; do
  log_stdin "$line"
  case "$line" in
    *'"subtype":"initialize"'*)
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"kern-models","response":{"models":[{"value":"default","resolvedModel":"claude-fixture-1"},{"value":"fixture","resolvedModel":"claude-fixture-1","displayName":"Fixture 1","supportedEffortLevels":["low","high"]}]}}}\n'
      ;;
    *'"type":"user"'*|*'"type": "user"'*)
      TURN_COUNT=$((TURN_COUNT + 1))
      case "$line" in
        *"SCENARIO_BLOCKING"*)
          trap '' INT
          printf '{"type":"system","subtype":"init","session_id":"%s","model":"%s"}\n' "$SESSION_ID" "$MODEL"
          (trap '' INT; sleep 60) &
          GC_PID=$!
          if [ -n "${FAKE_CLAUDE_LOG_DIR:-}" ]; then
            printf '%s\n' "$GC_PID" > "$FAKE_CLAUDE_LOG_DIR/grandchild.pid"
          fi
          wait
          exit 0
          ;;
        *"SCENARIO_STEER"*)
          printf '{"type":"system","subtype":"init","session_id":"%s","model":"%s"}\n' "$SESSION_ID" "$MODEL"
          printf '{"type":"assistant","delta":true,"text":"Working on task... "}\n'
          if IFS= read -r steer_line; then
            log_stdin "$steer_line"
          fi
          printf '{"type":"assistant","delta":true,"text":"Steer applied."}\n'
          printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"Working on task... Steer applied.","usage":{"input_tokens":180,"output_tokens":50,"cache_read_input_tokens":15,"cache_creation_input_tokens":5},"total_cost_usd":0.0051}\n' "$SESSION_ID"
          ;;
        *"SCENARIO_PERMISSION"*)
          printf '{"type":"system","subtype":"init","session_id":"%s","model":"%s"}\n' "$SESSION_ID" "$MODEL"
          printf '{"type":"control_request","request_id":"perm-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"cargo test"},"description":"Run test suite"}}\n'
          if IFS= read -r resp_line; then
            log_stdin "$resp_line"
            case "$resp_line" in
              *'"behavior":"allow"'*|*'"behavior": "allow"'*)
                printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu-1","name":"Bash","input":{"command":"cargo test"}}]}}\n'
                printf '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu-1","content":"ok","is_error":false}]}}\n'
                printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"Permission approved and tests passed","usage":{"input_tokens":200,"output_tokens":60},"total_cost_usd":0.0062}\n' "$SESSION_ID"
                ;;
              *)
                printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"Permission denied; command skipped","usage":{"input_tokens":140,"output_tokens":30},"total_cost_usd":0.0031}\n' "$SESSION_ID"
                ;;
            esac
          fi
          ;;
        *"SCENARIO_INTERRUPT"*)
          printf '{"type":"system","subtype":"init","session_id":"%s","model":"%s"}\n' "$SESSION_ID" "$MODEL"
          printf '{"type":"assistant","delta":true,"text":"Long task started..."}\n'
          while IFS= read -r ctrl_line; do
            log_stdin "$ctrl_line"
            case "$ctrl_line" in
              *'"interrupt"'*)
                printf '{"type":"control_response","response":{"subtype":"success","request_id":"int-ack"}}\n'
                printf '{"type":"result","subtype":"interrupted","is_error":true,"session_id":"%s","result":"Turn interrupted by user"}\n' "$SESSION_ID"
                break
                ;;
            esac
          done
          ;;
        *"SCENARIO_STRUCTURED_INVALID"*)
          printf '{"type":"system","subtype":"init","session_id":"%s","model":"%s"}\n' "$SESSION_ID" "$MODEL"
          printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"{\\"summary\\":42}","structured_output":{"summary":42},"usage":{"input_tokens":80,"output_tokens":10},"total_cost_usd":0.0012}\n' "$SESSION_ID"
          ;;
        *"SCENARIO_STRUCTURED_WITH_TYPE_KEY"*)
          printf '{"type":"system","subtype":"init","session_id":"%s","model":"%s"}\n' "$SESSION_ID" "$MODEL"
          printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"{\\"type\\":\\"feature\\",\\"summary\\":\\"Valid with type keyword\\",\\"approved\\":true}","structured_output":{"type":"feature","summary":"Valid with type keyword","approved":true},"usage":{"input_tokens":100,"output_tokens":20},"total_cost_usd":0.0021}\n' "$SESSION_ID"
          ;;
        *"SCENARIO_STRUCTURED"*)
          printf '{"type":"system","subtype":"init","session_id":"%s","model":"%s"}\n' "$SESSION_ID" "$MODEL"
          printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"{\\"summary\\":\\"Claude review ok\\",\\"approved\\":true}","structured_output":{"summary":"Claude review ok","approved":true},"usage":{"input_tokens":120,"output_tokens":25},"total_cost_usd":0.0029}\n' "$SESSION_ID"
          ;;
        *"SCENARIO_ACTIVITY"*)
          printf '%s\n' '{"type":"system","subtype":"init","session_id":"claude-activity","model":"m"}'
          printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"Thinking about "}}}'
          printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"it. "}}}'
          printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Thinking about it. "}]}}'
          printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Reading "}}}'
          printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"now. "}}}'
          printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"Reading now. "}]}}'
          printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu-plan","name":"TodoWrite","input":{"todos":[{"content":"Read","status":"in_progress"}]}}]}}'
          printf '%s\n' '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu-plan","content":"ok"}]}}'
          printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu-edit","name":"Edit","input":{"file_path":"src/lib.rs"}}]}}'
          printf '%s\n' '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu-edit","content":"edited"}]}}'
          printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"All done."}}}'
          printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"All done."}]}}'
          printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"All done."}]}}'
          printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"session_id":"claude-activity","result":"All done."}'
          ;;
        *"SCENARIO_SLOW"*)
          printf '{"type":"system","subtype":"init","session_id":"%s","model":"%s"}\n' "$SESSION_ID" "$MODEL"
          sleep 3
          printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"slow turn %s completed","usage":{"input_tokens":90,"output_tokens":15},"total_cost_usd":0.0015}\n' "$SESSION_ID" "$TURN_COUNT"
          ;;
        *"SCENARIO_RATE_LIMIT"*)
          printf '{"type":"system","subtype":"init","session_id":"%s","model":"%s"}\n' "$SESSION_ID" "$MODEL"
          printf '{"type":"result","subtype":"error","is_error":true,"session_id":"%s","result":"Rate limit exceeded; retry after 2026-12-03T08:00:00Z","reset_at":"2026-12-03T08:00:00Z"}\n' "$SESSION_ID"
          ;;
        *"SCENARIO_SECRET_LEAK"*)
          PART_A="${FAKE_SECRET_PART_A:-}"
          PART_B="${FAKE_SECRET_PART_B:-}"
          printf '{"type":"system","subtype":"init","session_id":"%s","model":"%s"}\n' "$SESSION_ID" "$MODEL"
          printf '{"type":"assistant","delta":true,"text":"Token is %s"}\n' "$PART_A"
          printf '{"type":"assistant","delta":true,"text":"%s end."}\n' "$PART_B"
          printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu-sec","name":"Bash","input":{"command":"echo %s%s"}}]}}\n' "$PART_A" "$PART_B"
          printf '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu-sec","content":"%s%s","is_error":false}]}}\n' "$PART_A" "$PART_B"
          printf '{"type":"control_request","request_id":"perm-sec","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"export KEY=%s%s"},"description":"Use %s%s"}}\n' "$PART_A" "$PART_B" "$PART_A" "$PART_B"
          if IFS= read -r sec_resp; then
            log_stdin "$sec_resp"
          fi
          printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"Done %s%s","usage":{"input_tokens":90,"output_tokens":20},"total_cost_usd":0.0018}\n' "$SESSION_ID" "$PART_A" "$PART_B"
          ;;
        *)
          printf '{"type":"system","subtype":"init","session_id":"%s","model":"%s"}\n' "$SESSION_ID" "$MODEL"
          printf '{"type":"content_block_delta","delta":{"type":"text_delta","text":"Turn %s reply "}}\n' "$TURN_COUNT"
          printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu-%s","name":"Edit","input":{"file_path":"src/lib.rs"}}]}}\n' "$TURN_COUNT"
          printf '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu-%s","content":"edited","is_error":false}]}}\n' "$TURN_COUNT"
          if [ -n "$RESUME_ID" ]; then
            printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"resumed:%s pid=%s turn=%s","usage":{"input_tokens":150,"output_tokens":45,"cache_read_input_tokens":20,"cache_creation_input_tokens":10},"total_cost_usd":0.0042}\n' "$SESSION_ID" "$RESUME_ID" "$$" "$TURN_COUNT"
          else
            printf '{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"ok pid=%s turn=%s","usage":{"input_tokens":150,"output_tokens":45,"cache_read_input_tokens":20,"cache_creation_input_tokens":10},"total_cost_usd":0.0042}\n' "$SESSION_ID" "$$" "$TURN_COUNT"
          fi
          ;;
      esac
      ;;
  esac
done
