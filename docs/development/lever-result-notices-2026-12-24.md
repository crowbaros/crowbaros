# Results while the parent works

On December 24, 2026 UTC I ran the real Codex CLI 0.180.0 and Claude Code
2.1.354 as the parent of three tasks. Both used scripted Models on loopback,
throwaway accounts and a proxy that led nowhere, so no prompt left the
machine. The three children ran on Lever's scripted harness, which let me
choose when each one finished.

## A working parent

The parent gave three tasks in one group, then ran one command after another.
Each command waited for a file. While a command ran, I let one child finish,
waited 1.5 seconds, checked that the command's process was still alive and
only then let it end. The children finished in the order 2, 1, 3. The parent
then read the first and third results with `task_result` and ended its turn.

| | Codex 0.180.0 | Claude Code 2.1.354 |
| --- | --- | --- |
| Notices in the working turn | 3, one for each task | 3, one for each task |
| Command that ran meanwhile | Kept running | Kept running and ended whole |
| When the Model saw the notice | At once. Codex ended the tool's wait and said that the command still ran | With the result of the command |
| How it looked to the Model | A user message | Under “The user sent a new message while you were working” |
| Report after the turn | One, with the second result only | One, with the second result only |

Both present the notice to the Model as the user's message. The words
`[From Lever, not the person]` at the start of the notice are what set it apart.

## A waiting parent

The same thread gave three more tasks and ended its turn, first without a
choice and then with `"report":"group"`.

| After | Each result | The whole group |
| --- | --- | --- |
| First child | 1 turn | None |
| Second child | 2 turns | None |
| Third child | 3 turns | 1 turn |

Both harnesses gave the same counts.

## What this leaves out

The Models were scripted, so this says nothing about how a real one acts on a
notice. OpenCode and Antigravity did not run as the parent. The drawer was not
open.
