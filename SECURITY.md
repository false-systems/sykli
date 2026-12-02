# Security

Report vulnerabilities privately to yair.etziony@gmail.com. Say what you
found, how to reproduce it, and which version; you will get an
acknowledgement within a week. There is no bug bounty.

Sykli runs the commands a repository declares, on the machine it is invoked
on, with that user's privileges. It does not sandbox them; a contract is as
trusted as the repository it lives in. Receipts are evidence of what ran,
bound to the tree and contract hash, and `sykli verify` detects a receipt
that no longer matches its tree; it does not detect a malicious task.

The landing gate (the pre-push hook and `sykli review`) stops an agent's
mistakes and cheap shortcuts, and records who reviewed with evidence: the
canonical path and sha256 of the reviewer program. It refuses a reviewer in a
temporary directory or in the repository, a review note without that
evidence, and an overrule from an agent session it can recognise. It does not
stop a determined process running as the same user: such a process can write
a review note with complete evidence, or start an overrule detached from its
agent ancestry. Receipts and review notes are records, not signatures.

A contract's `land` can make a change to named paths, and any change to
what `land` means, wait for a person's `sykli approve`. An approval has the
limits an overrule has: it refuses the agent sessions sykli recognises and
anything not at a terminal, and it is not proof of a person. A process
running as the same user can get past that check, or write an approval note
itself; the note records git's user name, which is a setting, not an
identity. A push cannot relax `land` on its own say, since a change to it
waits for a person, but a person's approval is only as strong as that check.

Release tarballs are checked against `SHA256SUMS` by `install.sh`, and the
Homebrew formula pins the same checksums.
