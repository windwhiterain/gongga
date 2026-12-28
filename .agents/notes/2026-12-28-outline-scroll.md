# Outline scroll, fixed key section, no title

Session `outline`, worktree `.worktrees/outline`, branch `feature/outline-scroll`.

## Requirement (user, 2026-12-28)

1. The history outline's scroll reuses the other scroll components' paradigm and gains
   go-to-bottom.
2. Marked nodes leave the scroll component and sit in a separate area below it, so a
   mark stays clickable whatever the scroll does.
3. The outline's title is removed; no other component uses one.

## Design

- `OutlineScroll` (panes.rs) is the shared scroll rule (`step_scroll`, also used by
  `Pane::scroll_by`): offset in node rows, `follow` newest, bound written by the frame,
  wheel gestures and the bottom action are its only writers.
- The outline column splits (`render::outline_areas`) into the scrolling node list on
  top and a fixed key section below: a rule plus the marked nodes newest first, present
  only while something is marked, leaving the scroll list at least one row.
- The scroll list draws the same `draw_bottom` hint when scrolled away from its newest
  node; `BottomTarget::Outline` / `Part::OutlineBottom` pin it to the newest node.
- `OutlineRow::Title` is gone.

## Rejected

- Keeping the key section inside the scroll rows: a marked node scrolled away could
  not be clicked, which is the report.
