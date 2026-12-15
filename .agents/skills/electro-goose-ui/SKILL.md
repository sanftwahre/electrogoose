---
name: electro-goose-ui
description: Design, implement, or review Electro Goose GPUI interfaces and interactions, including explorer panes, tabs, dialogs, menus, keyboard focus, themes, and media previews.
---

# Electro Goose UI and UX

Start with the affected workspace and input mode. Trace the existing action,
rendering code and focus owner. Check the relevant guide below for the
component or behavior you are changing.

## Fit the existing workspace

- Add a bar or button only when the user explicitly requests it. This includes
  toolbars, headers, footers and status bars. A feature request alone does not
  authorize new controls of these kinds. Use existing tab headers, context
  menus, the palette or shortcuts. If a new bar or button is necessary, ask first.
- Keep the file list and preview dominant. Use aligned rows, thin dividers
  and compact spacing. Follow the [visual design guide](../../../docs/guides/visual-design.md)
  for theme roles, typography, spacing and embedded Phosphor icons. Use
  `Theme` values in components and update the guide when roles change.
- Reuse the [workspace patterns](../../../docs/guides/components.md) for tabs,
  file rows, menus and status. Pair menu labels with useful aligned icons.
  Preserve full paths for actions and inspection when the display is shortened.
- For in-window decisions, forms and search, follow the [dialog and palette guide](../../../docs/guides/dialogs.md).
  Use the shared `modal` helpers and stable selectors. Keep routine progress
  in the affected workspace.

## Preserve interaction rules

- Keep the focused group, active tab, keyboard cursor and selected items
  distinct. Act on the selection. Give each action a keyboard and pointer
  path, a visible focus indicator and an accessible name. Restore focus on
  dismissal. Check [shortcut routing](../../../docs/features/shortcuts/customization.md)
  before changing a binding or handling keys in a new surface.
- Consult the [interaction record](../../../docs/guides/interactions.md) when
  changing navigation, dragging, previews or transfers. Honor Reduce motion.
  Keep work off the GPUI thread and discard results that no longer match
  the workspace, request or preview.
- Distinguish loading, empty, unavailable, unsupported and failed states.
  Before a consequential action, show the affected items, destination and
  consequence. Report conflicts, partial results and recovery steps accurately.

## Check the change

Exercise the affected flow by keyboard and pointer, including cancellation,
focus return and any disabled or error state. Check narrow and short windows,
long and non-Unicode names, large text, light and dark themes, contrast and
reduced motion where relevant. Use temporary fixtures for file operations.
Use the [verification notes](../../../docs/guides/verification.md) for device
checks. Report which checks ran and any limits on visual verification.
