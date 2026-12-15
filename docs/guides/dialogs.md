# Dialogs and command palette

Use [shared GPUI modal components](../../src/modal.rs) for decisions, short
tasks and focused searches. Keep routine progress in the [workspace](components.md).
Native prompts retain platform appearance. Context menus, docked panes and
full-window media views have their own interaction patterns.

## Build an in-window dialog

| Layer | Construction and dimensions |
| --- | --- |
| Overlay | Start with `modal::overlay("modal-<purpose>", theme)`. It sets the `Modal` key context, blocks workspace pointer input and centers the panel with at least 16 px clearance. Use the shared scrim, 28% ink in light themes and 48% black in dark themes. |
| Panel | Use one `modal::surface` with theme surface, 1 px border, 12 px corners and one soft shadow. Prefer `modal::dialog_panel` for forms and confirmations. Start at 496 px wide with 24 px side insets. Cap content-sized tables and pickers to the window. |
| Title | Use 18 px semibold sentence case with a relevant 20 px icon on a 32 px selected-color background. Align short context such as “SFTP” or “Local” to the right in 12 px muted ink. |
| Body | Scroll `modal::form_fields` while keeping title and actions visible. Leave 12–16 px between groups. Set 13 px medium labels 4 px above 32 px fields with 6 px corners, divider outline and accent focus ring. Give long values available width. |
| Footer | Use `modal::form_actions` with quiet background, 1 px top divider and right-aligned wrapping actions 8 px apart. Use 34 px buttons with 8 px corners. Put Cancel before the primary verb. Use accent for primary and danger for irreversible choices, with theme surface text in every theme. |

Confirmations identify affected items, destination and consequence. Preserve
access to full paths. Keep stable selectors such as `modal-file-info` and
`modal-palette`. Use `modal-<purpose>-<part>` IDs with matching debug selectors
and preserve selectors used by tests. Find existing dialogs with
`rg 'modal::overlay' src`. Provide screen reader semantics separately.

## Focus and forms

Start focus in the first editable field or a safe control. Tab and Shift+Tab
follow the visual order. Enter submits an editable form after text composition
finishes. Enter or Space activates a focused button. Escape cancels and returns
focus to the invoking control where possible. Keep validation messages next
to the relevant field, state how to correct the problem and focus the first
invalid field. Avoid dismissing an unfinished form on a background click.

Use `modal::tab` for alternate views of the same task. Mark selection with
semibold ink and a 2 px accent underline. Keep keyboard focus distinct from
selection. For mutually exclusive values within a form, use a compact grouped
control with a raised selected value. Keep a toggle's label clickable and
indent dependent options by 24 px. Keep saved-item removal separate from
opening or editing the item.

Use [**Connect to Server**](../../src/connection_dialog.rs) as the reference for sign-in forms. Let Host grow
beside an 84 px Port field. Keep credentials full width. Show only the fields
needed by the selected method and explain methods without fields in one muted
sentence. Align Browse… with its field across an 8 px gap. Give saved choices
a bounded, scrolling list and make password removal explicit.

## Command palette

Keep the [search modal](../../src/ux/palette.rs) stable at about 656 × 488 px
as results change, with the shared window clearance.

1. Show **All**, **Files**, **Recent** and **Connections** in that order.
   All includes available commands, workspaces, loaded files, recent local
   folders and saved connections. Respect the current workspace and mode.
   Show a dedicated title for specialized views such as comparison reports.
2. Focus the real single-line editor on open. Use a search icon, a 42 px field,
   a 2 px accent outline, a 3 px translucent focus ring and a 2 px caret
   visible even when empty. Keep the current scope visible while typing.
3. Keep results in a separate scrolling area. Use 36 px minimum rows, aligned
   icons, legible labels and right-aligned shortcut keycaps or context.
   Combine the selected fill with a leading accent marker. Keep hover quieter.
   Give empty, loading and error states specific text. Keep reports readable
   and avoid implying an action on an informational row.
4. Click a tab or use Tab and Shift+Tab to change scope. Keep the search text
   and input focus, reset the selection and scroll to the first result.
   Up and Down move through results, Enter performs the displayed action
   and Escape closes. Keep the keyboard hints visible below the list.

Use the [palette prefix reference](../features/shortcuts/workspaces.md#palette-searches)
for search scopes. Check long text, empty results, mouse and keyboard
selection, focus return and consequential actions in narrow and short windows
in light and dark themes.
