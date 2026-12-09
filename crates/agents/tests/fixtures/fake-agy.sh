#!/bin/bash
# Stands in for `agy acp`: newline-delimited JSON-RPC, one scenario per prompt.
# Files in the working directory change the handshake and keep a transcript.

if [ "$1" = "--version" ]; then
  echo "1.5.27"
  exit 0
fi
if [ "$1" != "acp" ]; then
  echo "unexpected arguments: $*" >&2
  exit 2
fi

SESSION="agy-sess-1"
LOAD=true
[ -f no-load ] && LOAD=false

reply() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$1" "$2"; }
update() {
  printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":%s}}\n' "$SESSION" "$1"
}
say() { update "{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"$1\"}}"; }
think() { update "{\"sessionUpdate\":\"agent_thought_chunk\",\"content\":{\"type\":\"text\",\"text\":\"$1\"}}"; }
ask() {
  printf '{"jsonrpc":"2.0","id":900,"method":"session/request_permission","params":{"sessionId":"%s","toolCall":{"toolCallId":"perm","title":"run tests","kind":"%s","rawInput":{"command":"cargo test"}},"options":[{"optionId":"always","kind":"allow_always","name":"Always"},{"optionId":"yes","kind":"allow_once","name":"Allow"},{"optionId":"no","kind":"reject_once","name":"Deny"}]}}\n' "$SESSION" "$1"
}
request_id() { printf '%s' "$1" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'; }

while IFS= read -r line; do
  printf '%s\n' "$line" >> transcript.jsonl
  ID=$(request_id "$line")
  case "$line" in
    *'"method":"initialize"'*)
      reply "$ID" "{\"protocolVersion\":1,\"agentCapabilities\":{\"loadSession\":$LOAD}}"
      ;;
    *'"method":"session/new"'*)
      reply "$ID" "{\"sessionId\":\"$SESSION\"}"
      ;;
    *'"method":"session/load"'*)
      # More history than the transport buffers.
      for _ in $(seq 1 300); do say "OLD HISTORY "; done
      reply "$ID" "null"
      ;;
    *'"method":"session/prompt"'*)
      case "$line" in
        *SCENARIO_TURN*)
          think "Looking at "
          think "the code. "
          say "Reading first. "
          update '{"sessionUpdate":"plan","entries":[{"content":"Read","priority":"high","status":"in_progress"},{"content":"Edit","priority":"low","status":"pending"}]}'
          update '{"sessionUpdate":"tool_call","toolCallId":"cmd","title":"ls","kind":"execute","status":"pending","rawInput":{"command":"ls"}}'
          update '{"sessionUpdate":"tool_call_update","toolCallId":"cmd","status":"in_progress","content":[{"type":"content","content":{"type":"text","text":"one "}}]}'
          update '{"sessionUpdate":"tool_call_update","toolCallId":"cmd","status":"completed","content":[{"type":"content","content":{"type":"text","text":"one two "}}]}'
          update '{"sessionUpdate":"tool_call","toolCallId":"edit","title":"Write notes","kind":"edit","status":"completed","content":[{"type":"diff","path":"notes.md","newText":"hi"}]}'
          say "Done."
          reply "$ID" '{"stopReason":"end_turn"}'
          ;;
        *SCENARIO_PERMISSION*|*SCENARIO_FETCH*)
          KIND=execute
          case "$line" in *SCENARIO_FETCH*) KIND=fetch ;; esac
          ask "$KIND"
          IFS= read -r answer
          printf '%s\n' "$answer" >> transcript.jsonl
          case "$answer" in
            *'"optionId":"yes"'*) say "allowed" ;;
            *'"optionId":"no"'*) say "denied" ;;
            *'"outcome":"cancelled"'*) say "cancelled" ;;
            *) say "unexpected" ;;
          esac
          reply "$ID" '{"stopReason":"end_turn"}'
          ;;
        *SCENARIO_CANCEL*)
          say "Working. "
          while IFS= read -r next; do
            printf '%s\n' "$next" >> transcript.jsonl
            case "$next" in
              *'"method":"session/cancel"'*)
                reply "$ID" '{"stopReason":"cancelled"}'
                break
                ;;
            esac
          done
          ;;
        *SCENARIO_HANG*)
          say "Working. "
          trap '' INT
          sleep 60 &
          wait
          ;;
        *SCENARIO_STRUCTURED_INVALID*)
          say "not json"
          reply "$ID" '{"stopReason":"end_turn"}'
          while IFS= read -r next; do
            say "still not json"
            reply "$(request_id "$next")" '{"stopReason":"end_turn"}'
            break
          done
          ;;
        *SCENARIO_STRUCTURED*)
          say '{\"summary\":\"ok\"}'
          reply "$ID" '{"stopReason":"end_turn"}'
          ;;
        *SCENARIO_RATE_LIMIT*)
          printf '{"jsonrpc":"2.0","id":%s,"error":{"code":429,"message":"RESOURCE_EXHAUSTED: quota resets at 2999-01-01T10:00:00Z"}}\n' "$ID"
          ;;
        *)
          say "Hello."
          reply "$ID" '{"stopReason":"end_turn"}'
          ;;
      esac
      ;;
  esac
done
