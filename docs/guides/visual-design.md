# Visual design

Give files and their previews the most space. Use cool paper surfaces,
crisp text, restrained electric blue, aligned rows and subtle separators.
Reserve shadows for floating surfaces. Avoid decorative gradients, cards
around individual files and icons that compete with filenames.

## Theme roles

Use [Theme](../../src/theme.rs) in components and update this reference when
roles change. The values below are for Paper. Midnight has a deeper background
and a lighter working surface. Graphite, Arctic and Golden Hour have their
own overrides. System follows window appearance changes at runtime.

| Role | Value | Intended use |
| --- | --- | --- |
| Background | `#F5F7FA` | Window background and quiet supporting regions |
| Surface | `#FFFFFF` | File and preview surfaces, controls, floating panels |
| Elevated | `#F1F4F8` | Subtle hover or secondary surface |
| Text | `#1D2939` | Primary labels, filenames, and values |
| Muted | `#596A7D` | Secondary metadata, hints, and shortcuts |
| Border | `#D9E0E8` | Pane dividers and resting control outlines |
| Divider | `#B7C2CF` | Input outlines and stronger pane boundaries |
| Accent | `#2463EB` | Focus indication and primary actions |
| Active dot | `#4F46E5` | Focused group marker |
| Amber | `#F5A83B` | Goose beak, arrival marks and translucent match highlights |
| Danger | `#A32D35` | Destructive confirmation |
| Selected | `#E4EEFF` | Selected rows and active context |

Use primary or muted ink for text. Selection needs a cue distinct from hover,
such as a focus indicator or label. Pair status colors with text or icons.
Define and test semantic error, warning and success colors before adding them.
Check [contrast in actual states](verification.md#check-a-ui-change).

## Measurements

| Element | Design target |
| --- | --- |
| Spacing | 4 or 8 px within controls, 12 or 16 px between related items, 24 px around major regions. Align labels and rows to common edges. |
| Text | IBM Plex Sans by default, system fallback for missing glyphs or failed registration. Sentence case, 13–14 px controls and rows, 12 px secondary text, 16–18 px titles. |
| Corners | Square panes, about 6 px for fields and row highlights, 8 px for buttons, 10–12 px for floating panels. |
| Edges | 1 px borders where needed. Use a soft shadow only for floating menus, dialogs and the palette. |
| Motion | About 100–150 ms for functional hover and focus transitions. Keep navigation and selection immediate. Respect Reduce motion. |

Keep larger text readable. Preserve the chosen font family and allow row
density to change independently. Do not encode meaning through size, weight
or capitalization alone. See the [interaction record](interactions.md) for
specific motion timings and density settings.

## Embed an icon

Use regular [Phosphor Icons](https://phosphoricons.com/) for interface controls
and generic file types. Use filled variants selectively for state. Pair each
icon with a visible label or accessible name. Keep the original goose and
two-tone folder artwork distinct.

1. Add the SVG to [the Phosphor directory](../../assets/icons/phosphor/)
   and retain its [MIT license](../../assets/icons/phosphor/LICENSE).
2. In [assets.rs](../../src/assets.rs), add a path constant, an `include_bytes!`
   entry in `Assets::load` and the matching `Assets::list` entry. Registration
   through `Application::with_assets` makes the embedded icon independent of
   the working directory.
3. Set size and text color on the GPUI `svg()` itself. Parent color alone
   leaves the SVG invisible in GPUI 0.2.2. For the 16 px regular X Circle
   tab close icon, group hover lets the whole control change its tint.

```rust
div()
    .group("close-tab-icon")
    .child(
        svg()
            .path(assets::CLOSE_TAB_ICON)
            .size(px(16.))
            .text_color(theme.muted)
            .group_hover("close-tab-icon", move |style| {
                style.text_color(theme.text)
            }),
    )
```

GPUI tints an alpha mask, so a duotone SVG loses its original colors.
Use an image rendering path when those colors matter. Check the running app
for legibility at the intended sizes and display scales.
