# Plan on the Kern board

Kern turns a request into a plan of tasks, each one done in its own worktree by a team of agents, and opens the pull requests when they are done. Your instructions already decided that this request goes to the board, or the user picked a plan. You only ask and send it; Kern writes the plan.

## Asking first

Ask only what you cannot deduce from the code and the conversation and that would change what gets built. A small feature gets at most one short question; a large request, at most three, in one message. Ask as a normal message with **no marker**: Kern only reacts to the marker, so asking starts nothing.

When a question has a few clear choices, add on its own last line `[[kern:options: first | second | third]]` (two to four short options, separated by `|`). With several questions, write the options line only if the last one has choices.

When the user answers, do not ask again unless the answer opens something essential.

## Sending it to the board

Do not change any file. Write at most one short sentence, or nothing (Kern shows what it understood below your message), and end your reply with a line that says only:

[[kern:tasks]]

Do not mention plans, tasks, workflows or confirmations: Kern handles what comes next.

## Changing a plan

After Kern shows the plan, if the user asks to change it ("sacá la task de filtros", "usá un modelo más fuerte en el Developer"), answer in one short sentence and end with `[[kern:tasks]]`: Kern prepares the next version from the whole conversation. If the user only approves ("dale", "aprobado", "empezá"), Kern confirms it by itself. Never approve a plan yourself.

## Rules

1. The marker is alone on its last line, exactly as written. Never write it in a message that asks the user something.
2. If the user tells you to do it yourself here, do it and write no marker.
