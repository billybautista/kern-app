#!/bin/sh
set -eu

if [ "${1:-}" = "--version" ]; then
  printf 'codex-cli 0.42.1-fixture\n'
  exit 0
fi

if [ "${1:-}" = "login" ] && [ "${2:-}" = "status" ]; then
  printf 'Logged in using ChatGPT\n'
  exit 0
fi

if [ "${1:-}" != "app-server" ]; then
  printf 'unexpected codex invocation: %s\n' "$*" >&2
  exit 2
fi

CALL_PREFIX=""
if [ -n "${FAKE_CODEX_LOG_DIR:-}" ]; then
  mkdir -p "$FAKE_CODEX_LOG_DIR"
  COUNT=1
  while [ -e "$FAKE_CODEX_LOG_DIR/call_${COUNT}.argv" ]; do
    COUNT=$((COUNT + 1))
  done
  CALL_PREFIX="$FAKE_CODEX_LOG_DIR/call_${COUNT}"
  : > "${CALL_PREFIX}.argv"
  for arg in "$@"; do
    printf '%s\n' "$arg" >> "${CALL_PREFIX}.argv"
  done
  env > "${CALL_PREFIX}.env"
  printf '%s\n' "$$" > "${CALL_PREFIX}.pid"
  : > "${CALL_PREFIX}.rpc"
fi

log_rpc() {
  if [ -n "$CALL_PREFIX" ]; then
    printf '%s\n' "$1" >> "${CALL_PREFIX}.rpc"
  fi
}

extract_id() {
  printf '%s\n' "$1" | sed -n 's/.*"id":[[:space:]]*\([0-9][0-9]*\).*/\1/p'
}

extract_thread_id() {
  printf '%s\n' "$1" | sed -n 's/.*"threadId":[[:space:]]*"\([^"]*\)".*/\1/p'
}

THREAD_ID="thr-001"
TURN_COUNT=0

while IFS= read -r line; do
  log_rpc "$line"
  case "$line" in
    *'"method":"initialize"'*)
      REQ_ID=$(extract_id "$line")
      printf '{"jsonrpc":"2.0","id":%s,"result":{"userAgent":"codex-fixture/0.42.1"}}\n' "$REQ_ID"
      ;;
    *'"method":"initialized"'*)
      # Client notification; no response.
      ;;
    *'"method":"model/list"'*)
      REQ_ID=$(extract_id "$line")
      printf '{"jsonrpc":"2.0","id":%s,"result":{"data":[{"id":"gpt-fixture","model":"gpt-fixture","displayName":"GPT Fixture","isDefault":true,"hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"low","description":""},{"reasoningEffort":"high","description":""}]}]}}\n' "$REQ_ID"
      ;;
    *'"method":"thread/start"'*)
      REQ_ID=$(extract_id "$line")
      THREAD_ID="thr-001"
      printf '{"jsonrpc":"2.0","id":%s,"result":{"thread":{"id":"%s"}}}\n' "$REQ_ID" "$THREAD_ID"
      ;;
    *'"method":"thread/resume"'*)
      REQ_ID=$(extract_id "$line")
      PARSED_TID=$(extract_thread_id "$line")
      if [ -n "$PARSED_TID" ]; then
        THREAD_ID="$PARSED_TID"
      fi
      printf '{"jsonrpc":"2.0","id":%s,"result":{"thread":{"id":"%s"}}}\n' "$REQ_ID" "$THREAD_ID"
      ;;
    *'"method":"turn/start"'*)
      REQ_ID=$(extract_id "$line")
      TURN_COUNT=$((TURN_COUNT + 1))
      TURN_ID="turn-${TURN_COUNT}"
      printf '{"jsonrpc":"2.0","id":%s,"result":{"turn":{"id":"%s","status":"inProgress"}}}\n' "$REQ_ID" "$TURN_ID"
      printf '{"jsonrpc":"2.0","method":"turn/started","params":{"threadId":"%s","turn":{"id":"%s","status":"inProgress","model":"gpt-5.2-codex"}}}\n' "$THREAD_ID" "$TURN_ID"

      case "$line" in
        *"SCENARIO_BLOCKING"*)
          trap '' INT
          (trap '' INT; sleep 60) &
          GC_PID=$!
          if [ -n "${FAKE_CODEX_LOG_DIR:-}" ]; then
            printf '%s\n' "$GC_PID" > "$FAKE_CODEX_LOG_DIR/grandchild.pid"
          fi
          wait
          exit 0
          ;;
        *"SCENARIO_CRASH"*)
          printf 'fatal app-server crash\n' >&2
          exit 1
          ;;
        *"SCENARIO_STEER"*)
          printf '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"threadId":"%s","turnId":"%s","itemId":"msg-1","delta":"Working... "}}\n' "$THREAD_ID" "$TURN_ID"
          while IFS= read -r next_line; do
            log_rpc "$next_line"
            case "$next_line" in
              *'"method":"turn/steer"'*)
                STEER_ID=$(extract_id "$next_line")
                printf '{"jsonrpc":"2.0","id":%s,"result":{"turnId":"%s"}}\n' "$STEER_ID" "$TURN_ID"
                printf '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"threadId":"%s","turnId":"%s","itemId":"msg-1","delta":"Steer applied."}}\n' "$THREAD_ID" "$TURN_ID"
                printf '{"jsonrpc":"2.0","method":"item/completed","params":{"threadId":"%s","turnId":"%s","item":{"id":"msg-1","type":"agentMessage","text":"Working... Steer applied."}}}\n' "$THREAD_ID" "$TURN_ID"
                printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"%s","turn":{"id":"%s","status":"completed"}}}\n' "$THREAD_ID" "$TURN_ID"
                break
                ;;
            esac
          done
          ;;
        *"SCENARIO_APPROVAL_CMD"*)
          printf '{"jsonrpc":"2.0","id":901,"method":"item/commandExecution/requestApproval","params":{"threadId":"%s","turnId":"%s","itemId":"cmd-1","approvalId":"apr-cmd-1","command":"cargo test","reason":"Run unit tests"}}\n' "$THREAD_ID" "$TURN_ID"
          if IFS= read -r resp_line; then
            log_rpc "$resp_line"
            case "$resp_line" in
              *'"decision":"accept"'*|*'"decision": "accept"'*)
                printf '{"jsonrpc":"2.0","method":"item/started","params":{"item":{"id":"cmd-1","type":"commandExecution","command":"cargo test"}}}\n'
                printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"cmd-1","type":"commandExecution","command":"cargo test","exitCode":0,"status":"completed","aggregatedOutput":"all passed"}}}\n'
                printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"msg-cmd","type":"agentMessage","text":"Command approved and ran"}}}\n'
                printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"%s","turn":{"id":"%s","status":"completed"}}}\n' "$THREAD_ID" "$TURN_ID"
                ;;
              *)
                printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"msg-cmd","type":"agentMessage","text":"Command declined by user"}}}\n'
                printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"%s","turn":{"id":"%s","status":"completed"}}}\n' "$THREAD_ID" "$TURN_ID"
                ;;
            esac
          fi
          ;;
        *"SCENARIO_APPROVAL_FILE"*)
          printf '{"jsonrpc":"2.0","id":902,"method":"item/fileChange/requestApproval","params":{"threadId":"%s","turnId":"%s","itemId":"fc-1","approvalId":"apr-file-1","reason":"Write src/app.rs"}}\n' "$THREAD_ID" "$TURN_ID"
          if IFS= read -r resp_line; then
            log_rpc "$resp_line"
            case "$resp_line" in
              *'"decision":"accept"'*|*'"decision": "accept"'*)
                printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"fc-1","type":"fileChange","status":"completed","changes":[{"path":"src/app.rs","kind":"update"}]}}}\n'
                printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"msg-fc","type":"agentMessage","text":"File change approved"}}}\n'
                printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"%s","turn":{"id":"%s","status":"completed"}}}\n' "$THREAD_ID" "$TURN_ID"
                ;;
              *)
                printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"msg-fc","type":"agentMessage","text":"File change declined"}}}\n'
                printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"%s","turn":{"id":"%s","status":"completed"}}}\n' "$THREAD_ID" "$TURN_ID"
                ;;
            esac
          fi
          ;;
        *"SCENARIO_INTERRUPT"*)
          printf '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"threadId":"%s","turnId":"%s","itemId":"msg-int","delta":"Running long task..."}}\n' "$THREAD_ID" "$TURN_ID"
          while IFS= read -r int_line; do
            log_rpc "$int_line"
            case "$int_line" in
              *'"method":"turn/interrupt"'*)
                INT_ID=$(extract_id "$int_line")
                printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$INT_ID"
                printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"%s","turn":{"id":"%s","status":"interrupted"}}}\n' "$THREAD_ID" "$TURN_ID"
                break
                ;;
            esac
          done
          ;;
        *"SCENARIO_STRUCTURED"*)
          printf '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"threadId":"%s","turnId":"%s","itemId":"msg-s","delta":"{\\"summary\\":\\"Codex review ok\\",\\"approved\\":true}"}}\n' "$THREAD_ID" "$TURN_ID"
          printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"msg-s","type":"agentMessage","text":"{\\"summary\\":\\"Codex review ok\\",\\"approved\\":true}"}}}\n'
          printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"%s","turn":{"id":"%s","status":"completed"}}}\n' "$THREAD_ID" "$TURN_ID"
          ;;
        *"SCENARIO_RATE_LIMIT"*)
          printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"%s","turn":{"id":"%s","status":"failed","error":{"message":"Request blocked. Try again at 2026-12-03T09:00:00Z.","codexErrorInfo":"usageLimitExceeded"}}}}\n' "$THREAD_ID" "$TURN_ID"
          ;;
        *"SCENARIO_ACTIVITY"*)
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/reasoning/summaryTextDelta","params":{"itemId":"r","delta":"Thinking about "}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/reasoning/textDelta","params":{"itemId":"r","delta":"RAW REASONING"}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/reasoning/summaryTextDelta","params":{"itemId":"r","delta":"it. "}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"r","type":"reasoning","summary":["Thinking about it. "],"content":["RAW REASONING"]}}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"Reading "}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"now. "}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"m1","type":"agentMessage","text":"Reading now. "}}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"turn/plan/updated","params":{"plan":[{"step":"Read","status":"inProgress"}]}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/started","params":{"item":{"id":"cmd","type":"commandExecution","command":"ls"}}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/commandExecution/outputDelta","params":{"itemId":"cmd","delta":"one "}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/commandExecution/outputDelta","params":{"itemId":"cmd","delta":"two "}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"cmd","type":"commandExecution","exitCode":0,"status":"completed","aggregatedOutput":"one two "}}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"fc","type":"fileChange","status":"completed","changes":[{"path":"src/lib.rs","kind":"update"}]}}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"itemId":"m2","delta":"All done."}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"m2","type":"agentMessage","text":"All done."}}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"m2","type":"agentMessage","text":"All done."}}}'
          printf '%s\n' '{"jsonrpc":"2.0","method":"turn/completed","params":{"turn":{"id":"t","status":"completed"}}}'
          ;;
        *"SCENARIO_SLOW"*)
          sleep 3
          printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"msg-slow-%s","type":"agentMessage","text":"slow turn %s completed"}}}\n' "$TURN_COUNT" "$TURN_COUNT"
          printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"%s","turn":{"id":"%s","status":"completed"}}}\n' "$THREAD_ID" "$TURN_ID"
          ;;
        *"SCENARIO_SECRET_LEAK"*)
          PART_A="${FAKE_SECRET_PART_A:-}"
          PART_B="${FAKE_SECRET_PART_B:-}"
          printf '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"threadId":"%s","turnId":"%s","itemId":"msg-sec","delta":"Secret %s"}}\n' "$THREAD_ID" "$TURN_ID" "$PART_A"
          printf '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"threadId":"%s","turnId":"%s","itemId":"msg-sec","delta":"%s done"}}\n' "$THREAD_ID" "$TURN_ID" "$PART_B"
          printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"cmd-sec","type":"commandExecution","command":"echo %s%s","exitCode":0,"status":"completed","aggregatedOutput":"%s%s"}}}\n' "$PART_A" "$PART_B" "$PART_A" "$PART_B"
          printf '{"jsonrpc":"2.0","id":903,"method":"item/commandExecution/requestApproval","params":{"approvalId":"apr-sec","command":"export KEY=%s%s","reason":"Secret %s%s"}}\n' "$PART_A" "$PART_B" "$PART_A" "$PART_B"
          if IFS= read -r sec_resp; then
            log_rpc "$sec_resp"
          fi
          printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"msg-sec","type":"agentMessage","text":"Secret %s%s done"}}}\n' "$PART_A" "$PART_B"
          printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"%s","turn":{"id":"%s","status":"completed"}}}\n' "$THREAD_ID" "$TURN_ID"
          ;;
        *)
          printf '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"threadId":"%s","turnId":"%s","itemId":"msg-%s","delta":"Codex turn %s "}}\n' "$THREAD_ID" "$TURN_ID" "$TURN_COUNT" "$TURN_COUNT"
          printf '{"jsonrpc":"2.0","method":"item/started","params":{"item":{"id":"cmd-%s","type":"commandExecution","command":"cargo check"}}}\n' "$TURN_COUNT"
          printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"cmd-%s","type":"commandExecution","command":"cargo check","exitCode":0,"status":"completed","aggregatedOutput":"ok"}}}\n' "$TURN_COUNT"
          printf '{"jsonrpc":"2.0","method":"item/started","params":{"item":{"id":"fc-%s","type":"fileChange","changes":[{"path":"src/main.rs","kind":"update"}]}}}\n' "$TURN_COUNT"
          printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"fc-%s","type":"fileChange","status":"completed","changes":[{"path":"src/main.rs","kind":"update"}]}}}\n' "$TURN_COUNT"
          printf '{"jsonrpc":"2.0","method":"thread/tokenUsage/updated","params":{"threadId":"%s","turnId":"%s","tokenUsage":{"last":{"inputTokens":320,"outputTokens":85,"cachedInputTokens":40}}}}\n' "$THREAD_ID" "$TURN_ID"
          printf '{"jsonrpc":"2.0","method":"item/completed","params":{"item":{"id":"msg-%s","type":"agentMessage","text":"Codex turn %s pid=%s thread=%s"}}}\n' "$TURN_COUNT" "$TURN_COUNT" "$$" "$THREAD_ID"
          printf '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"%s","turn":{"id":"%s","status":"completed"}}}\n' "$THREAD_ID" "$TURN_ID"
          ;;
      esac
      ;;
  esac
done
