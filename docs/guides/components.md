# Workspace components

The existing tab-group headers provide the window controls. Keep the simple
**+** beside the tabs and restore minimized tabs from the group header.
Use existing menus, shortcuts and the palette for new actions. Follow the
[project skill](../../.agents/skills/electro-goose-ui/SKILL.md) on explicit
requests for new bars or buttons. Keep the file list dominant and let both
it and the optional preview shrink without hiding essential controls.

## Tabs and navigation

Use compact labels. Distinguish active, inactive, disabled and keyboard-focused
states. The underline identifies a selected tab and the dot identifies the
focused group. Keep minimize and close in the context menu and expose commands
through the palette and [keyboard settings](../features/shortcuts/customization.md).

Dragging onto another tab reorders or moves between groups. Dragging to an
edge docks side by side or stacked. Separate groups and panes with thin
dividers. Preserve the underlying path when abbreviating labels. Make distinct
locations identifiable and full paths inspectable. See [interaction timings](interactions.md#movement-and-selection).

## File list

Use dense aligned rows. Give names the most room and align size and date
columns. Keep type icons consistent. Make sorting direction, hover, cursor,
multi-selection and inactive-window selection independently legible. Reserve
space for an unclipped focus outline. Combine the selected surface with a
non-color cue. Keep full names inspectable after truncation.

## Preview

Show the current selection on a neutral background. Preserve aspect ratio
and avoid silent cropping. Use a checkerboard only to communicate transparency.
Keep the filename, metadata, fit, zoom and playback controls in predictable
places. Explain loading, unsupported files and failures separately. Offer
a useful next action when available. Follow the [preview lifecycle](../features/media/review.md)
when the selection changes.

## Controls, fields and menus

| Component | Pattern |
| --- | --- |
| Primary button | Use a filled accent for the single most important local action. Give destructive actions an explicit label and danger color. |
| Secondary button | Use a surface fill, subtle border and primary text. A quiet toolbar action can omit the resting border when its purpose stays clear. |
| Button states | Aim for 32–36 px height and at least 12 px horizontal text padding. Use subtle hover, stronger brief press feedback and a visible accent focus outline. Keep disabled labels legible and explain non-obvious reasons. |
| Field | Use a surface fill, subtle border, readable placeholder, persistent label and visible focus outline. |
| Menu | Use a bordered surface, soft shadow and comfortable rows. Align useful icons with visible labels in context menus and dropdowns. Omit icons only when they add no meaning. Align shortcut hints opposite the command. |

Keep essential actions discoverable without hover. Distinguish keyboard
selection from hover and explain empty results. Escape dismisses transient
surfaces and returns focus to the invoker where possible. See [dialogs](dialogs.md)
for form controls and confirmations.

## Status and recovery

Use the existing compact status bar below each visible workspace. Give it
a quiet background, thin top divider and secondary text. Show folder, file
and selection counts for explorer tabs. A dash indicates unavailable data.
Other workspace types should show their relevant activity.

Describe what happened, which item or destination was affected and what
the user can do next. Distinguish empty folders, loading, inaccessible
locations, unsupported previews and failures. Keep routine progress nearby
and use a dialog for a decision. Report conflicts and partial results
without implying that failed items succeeded.
