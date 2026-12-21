# Opening a Claude Code terminal session in Lever

## Signed-in hardware check

On December 21, 2026 UTC, a separately authorized check used Claude Code
2.1.354 with a signed-in account, an empty project history and one synthetic
terminal exchange. Lever and its command-line client ran at `4e95e2768`,
based on `38de2f5c4` on main, with a fresh database and a single enabled
Claude Code instance.

The first `crowbar-agent --list` showed one thread with the expected title
and zero imported turns. Opening the thread with `crowbar-agent --resume`
and standard input closed showed the prompt and reply. The next list
showed one turn on the same thread. The saved record matched the original
session, instance, working folder and exchange. The source transcript
remained byte-for-byte unchanged.

The check sent no follow-up and used no tools or native helpers.

## Scripted coverage

The [discovery tests](../../lever/tests/suite/claude_code/discovery.rs)
use synthetic accounts and the Claude Code stub. They cover new files
appearing while Lever runs, separate instances, incomplete transcripts,
acts, helper work, duplicate prevention and continuation. They require
no signed-in account.
