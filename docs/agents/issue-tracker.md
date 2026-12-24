# Issue tracker: Codaset

Codaset is the only tracker for this repo. Tickets, specs and maps are cards in its project, worked
with the `codaset` CLI. Pull requests, CI and releases stay on GitHub, through `gh`.

You may create, edit, move, comment on, assign and close cards without asking. Open GitHub issues
from before the switch are cards too: leave the GitHub copies as they are.

## Before the first command

Every writer needs its own session, and every shell it starts needs the same value:

```sh
export CODASET_SESSION=$(codaset session)
codaset status                          # names this repo's project
codaset workflow view "GitHub Issues"   # status names and UUIDs
```

- Look status UUIDs up each time. `--status` and `--start` take only a UUID; `--to` takes a name.
- A card is named by its number, such as `PROS-12`. An old GitHub reference (`#42`, `owner/repo#42`)
  finds the card made from that issue: pass `42` or `owner/repo#42`.
- View a card before you change it, and its comments before you edit one. Codaset refuses a write
  over something you haven't read, or that changed since. Then read again and redo your change on the
  new text. Never resend the old body: once you have read the card it is accepted, and the other
  person's edit is lost.
- After an uncertain result, repeat the identical command in the same session. It can't apply twice.
- `--body-file -` reads Markdown from stdin. `close` has only `--comment`, so for several
  lines write a file and pass `--comment "$(cat <file>)"`.

## Conventions

- **Create**: `codaset card create --type feature --title "..." --body-file -`. Types are `bug`,
  `feature` and `chore`. It starts in Needs triage, unassigned.
- **Read**: `codaset card view <ref>` and `codaset card comments <ref> --paginate`. Read both.
- **List**: `codaset card list --paginate` shows this project's open cards. Narrow it with
  `--status <uuid>`, `--type`, `--unassigned`, `--blocked=false`. `codaset search "..."` finds text.
- **Edit**: `codaset card edit <ref> --title "..." --body-file -`. The body is replaced whole, so
  fetch it straight before editing, change that file and pass it to `--body-file`:
  `codaset card view <ref> --json > card.json && jq -r '.data.description // ""' card.json > body.md`.
  Work in a temporary directory.
- **Comment**: `codaset card comment <ref> --body-file -`.
- **Move**: `codaset card move <ref> --to "In progress"`. Use `move`, not `advance`, which picks the
  destination itself and can skip a status.
- **Claim one card**: view it, then `codaset card assign <ref> me --if-unassigned`. Codaset doesn't
  check that it is open or unblocked. If it has children it is a spec: take its next child instead.
  Only a claim that prints `saved` or `replayed` is yours. Agents share one sign-in, so seeing
  yourself as the assignee proves nothing. If it is refused, another session has the card: pick
  another. To give one up or hand it over, first move it back to Ready for agent if you had started it,
  since `next` offers only that status, then `codaset card unassign <ref>`.
- **Close**: `codaset card close <ref> --outcome Done --comment "..."`. The other outcomes are
  `"Won't do"` and `Duplicate`. The card keeps its last status: `(closed)` and the
  outcome show that it worked.
- **Parent and children**: `codaset card create-child <parent> --title "..." --body-file -`,
  `codaset card set-parent <ref> <parent>`, `codaset card children <parent> --paginate`. A child
  takes its parent's type unless you pass `--type`, and can't have children of its own.
- **Blocking**: `codaset card add-blocker <ref> <blocker>`, `codaset card blockers <ref>`. A card is
  unblocked when every blocker is closed.
- **Context only**: `codaset card add-related <ref> <other>`.

Only a person can confirm starting a blocked card or closing a parent with open children. The refusal
gives the page to send them to.

## Work through a parent

```sh
codaset card next <parent> --status <ready-for-agent-uuid> --start <in-progress-uuid>
codaset card claim-next <parent> <child> --status <ready-for-agent-uuid> --start <in-progress-uuid>
codaset card view <child>
codaset card move <child> --to "In progress"
```

`next` finds the first open, unassigned, unblocked child in the parent's order and says why it
skipped others. `claim-next` assigns it to you only if it is still the next. If it is refused, run
`next` again.

On an integration branch, a blocker merged to that branch counts as finished, though its card stays
open until the work is on `master`. `next` won't offer the cards it blocks, so choose them from
`card children` and `card blockers`, claim each with `card assign`, and leave it in Ready for agent
rather than asking a person to confirm the start. Once the branch is on `master`, close the tickets,
blockers first, then the spec.

## Commits, pull requests and closing

- Quote the card's number in the commit message and the pull request body, for example
  "Card: PROS-12". Nothing closes a card for you, so leave GitHub's closing keywords (`Fixes #12`) out.
- Whoever merges a pull request closes the cards it names.
- Close a card once its work is on `master`, never before, with a comment naming the commit there:
  `codaset card close PROS-12 --outcome Done --comment "Done in <sha>."`
  Local `master` counts only if the user told you to land there without pushing. Then add "not
  pushed yet" to the comment.

## Pull requests as a triage surface

**PRs as a request surface: no.**

A bare `#42` may be a pull request or an old issue: try `gh pr view 42`, then `codaset card view 42`.

## When a skill says "publish to the issue tracker"

Create a card. Give a spec's tickets the spec as their parent, add the blocking links, and only then
move the tickets to Ready for agent. If the work already has a card, make that card the spec instead of
creating a second one: add the spec to its body, below what is there. If that card is itself a child,
create the tickets under its parent and link each to it with `card add-related`. Where the skill
applies a triage label, [move the card](triage-labels.md). Once a spec has tickets, move the spec
itself to In progress, so that nobody takes it as a ticket.

## When a skill says "fetch the relevant ticket"

Read the card and its comments, and its parent and blockers if it has them.

## Wayfinding operations

Used by `/wayfinder`. The **map** is a card and its tickets are that card's children. Codaset has no
labels, so the title says what each one is.

- **Map**: a chore titled `Map: <name>`, holding the map body. Move it to In progress.
- **Ticket**: `card create-child <map> --type chore --title "Research: <name>"`. The word before the
  colon is the `wayfinder:<type>` label: `Research`, `Prototype`, `Grilling` or `Task`.
- **Blocking**: `card add-blocker`, in a second pass. Only then move every ticket to Ready for human,
  whatever its type, so that nobody claims one before its blockers exist, and agents looking for work
  to build pass it by.
- **Frontier**: `codaset card next <map> --status <ready-for-human-uuid>`.
- **Claim**: `codaset card claim-next <map> <ticket> --status <ready-for-human-uuid>`, or
  `card assign <ticket> me --if-unassigned` for one the user named. It is the session's first write.
  Leave the ticket in Ready for human: there is no need to start it.
- **Resolve**: `codaset card close <ticket> --outcome Done --comment "<answer>"`. Then fetch the map's
  body and edit it, adding only a line under `## Decisions so far`:
  `- [<ticket title>](<url from card view>) (PROS-12): <gist>`.
- **Rule out of scope**: `codaset card close <ticket> --outcome "Won't do" --comment "<why>"`, with no
  claim, and add its line under `## Out of scope`.
