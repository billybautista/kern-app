#!/bin/sh
set -eu

# Deterministic fake GitHub CLI (`gh`) for offline integration tests.
# Persists PR state per repository (derived from cwd) inside `$FAKE_GH_STATE_DIR`.

if [ -z "${FAKE_GH_STATE_DIR:-}" ]; then
  echo "FAKE_GH_STATE_DIR is not set" >&2
  exit 1
fi

mkdir -p "$FAKE_GH_STATE_DIR"

exec /usr/bin/env python3 - "$FAKE_GH_STATE_DIR" "$@" <<'PY'
import hashlib
import json
import os
import subprocess
import sys

state_dir = sys.argv[1]
args = sys.argv[2:]

if len(args) < 2 or args[0] != "pr":
    sys.stderr.write(f"unsupported fake-gh command: {args}\n")
    sys.exit(1)

subcmd = args[1]
rest = args[2:]

common_dir = subprocess.check_output(
    ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], text=True
).strip()
repo_root = os.path.dirname(os.path.realpath(common_dir))
repo_name = os.path.basename(repo_root) or "repo"
repo_key = hashlib.sha1(repo_root.encode("utf-8")).hexdigest()[:12]
state_path = os.path.join(state_dir, f"{repo_name}-{repo_key}.json")

def load_state():
    if os.path.exists(state_path):
        with open(state_path, "r", encoding="utf-8") as f:
            return json.load(f)
    return {"next_number": 1, "prs": []}

def save_state(state):
    tmp = f"{state_path}.{os.getpid()}.tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(state, f, indent=2)
    os.replace(tmp, state_path)

def remote_head(branch):
    out = subprocess.check_output(
        ["git", "ls-remote", "--heads", "origin", f"refs/heads/{branch}"], text=True
    ).split()
    return out[0] if out else None

def parse_flags(tokens):
    flags = {}
    positional = []
    i = 0
    while i < len(tokens):
        tok = tokens[i]
        if tok.startswith("--"):
            if i + 1 < len(tokens):
                flags[tok] = tokens[i + 1]
                i += 2
            else:
                flags[tok] = ""
                i += 1
        else:
            positional.append(tok)
            i += 1
    return positional, flags

def project(pr, fields):
    if not fields:
        return pr
    return {
        k: pr["state"].upper() if k == "state"
        else pr["base"] if k == "baseRefName"
        else pr.get(k)
        for k in fields
    }

state = load_state()
# GitHub follows the branch while a PR is open and freezes its head afterwards.
for item in state["prs"]:
    if item["state"] == "open":
        item["headRefOid"] = remote_head(item["head"]) or item.get("headRefOid")
if state["prs"]:
    save_state(state)

if subcmd == "list":
    _, flags = parse_flags(rest)
    head = flags.get("--head")
    st = flags.get("--state", "open")
    fields = [f.strip() for f in flags.get("--json", "").split(",") if f.strip()]
    matched = [
        project(pr, fields)
        for pr in state["prs"]
        if (head is None or pr["head"] == head)
        and (st == "all" or pr["state"] == st)
    ]
    print(json.dumps(matched))

elif subcmd == "create":
    _, flags = parse_flags(rest)
    head = flags.get("--head", "")
    base = flags.get("--base", "main")
    title = flags.get("--title", "")
    body = flags.get("--body", "")
    body_file = flags.get("--body-file")
    if body_file:
        with open(body_file, "r", encoding="utf-8") as f:
            body = f.read()
    head_sha = remote_head(head)
    # Opt-in: reject what GitHub rejects, an unpublished or empty branch.
    if os.environ.get("FAKE_GH_STRICT"):
        if head_sha is None:
            sys.stderr.write(f"head branch {head} has not been pushed\n")
            sys.exit(1)
        base_sha = remote_head(base)
        if base_sha is not None and subprocess.check_output(
            ["git", "rev-list", "--count", f"{base_sha}..{head_sha}"], text=True
        ).strip() == "0":
            sys.stderr.write(f"No commits between {base} and {head}\n")
            sys.exit(1)
    num = state["next_number"]
    state["next_number"] = num + 1
    url = f"https://github.com/test-org/{repo_name}/pull/{num}"
    pr = {
        "number": num,
        "url": url,
        "head": head,
        "base": base,
        "title": title,
        "body": body,
        "state": "open",
        "headRefOid": head_sha,
    }
    state["prs"].append(pr)
    save_state(state)
    print(url)

elif subcmd == "view":
    failure_marker = os.path.join(state_dir, "fail-next-view")
    if os.path.exists(failure_marker):
        os.unlink(failure_marker)
        sys.stderr.write("transient fake GitHub failure\n")
        sys.exit(1)
    positional, flags = parse_flags(rest)
    selector = positional[0] if positional else ""
    fields = [f.strip() for f in flags.get("--json", "").split(",") if f.strip()]
    # Like `gh`, a branch selector resolves to its newest pull request.
    found = None
    for pr in reversed(state["prs"]):
        if str(pr["number"]) == selector or pr["head"] == selector:
            found = pr
            break
    if found is None:
        sys.stderr.write(f"no pull request found for {selector}\n")
        sys.exit(1)
    print(json.dumps(project(found, fields)))

elif subcmd == "edit":
    positional, flags = parse_flags(rest)
    selector = positional[0] if positional else ""
    found = None
    for pr in state["prs"]:
        if str(pr["number"]) == selector or pr["head"] == selector:
            found = pr
            break
    if found is None:
        sys.stderr.write(f"no pull request found for {selector}\n")
        sys.exit(1)
    if "--title" in flags:
        found["title"] = flags["--title"]
    if "--body" in flags:
        found["body"] = flags["--body"]
    if "--body-file" in flags:
        with open(flags["--body-file"], "r", encoding="utf-8") as f:
            found["body"] = f.read()
    if "--base" in flags:
        found["base"] = flags["--base"]
    save_state(state)
    print(found["url"])

elif subcmd == "comment":
    positional, flags = parse_flags(rest)
    selector = positional[0] if positional else ""
    found = None
    for pr in state["prs"]:
        if str(pr["number"]) == selector or pr["head"] == selector:
            found = pr
            break
    if found is None:
        sys.stderr.write(f"no pull request found for {selector}\n")
        sys.exit(1)
    body = flags.get("--body", "")
    if "--body-file" in flags:
        with open(flags["--body-file"], "r", encoding="utf-8") as f:
            body = f.read()
    found.setdefault("comments", []).append(body)
    save_state(state)
    print(found["url"])

else:
    sys.stderr.write(f"unsupported fake-gh pr subcommand: {subcmd}\n")
    sys.exit(1)
PY
